// SPDX-License-Identifier: AGPL-3.0-or-later
// commander-free/src/fleet_agent.rs
//
// ═══════════════════════════════════════════════════════════════════════════
// Fleet agent — Free-side thin wrappers for in-app fleet onboarding (PAID)
// ═══════════════════════════════════════════════════════════════════════════
//
// Each command is a thin #[tauri::command] shim that:
//   1. Gate-checks the explicit signed Fleet service entitlement.
//   2. Persists the config change to settings (app.fleet.*).
//   3. Delegates the runtime action to the Pro sidecar via dispatch_paid_command.
//
// PINNED feature_ids (do NOT rename — Pro handlers.rs matches on these):
//   "fleet_agent_configure"   → Pro: fleet_push::configure
//   "fleet_agent_status"      → Pro: fleet_push::status
//   "fleet_agent_disconnect"  → Pro: fleet_push::disconnect
//
// AV hygiene (lint:strings-free invariant): this file MUST NOT contain fleet
// server URLs or anything resembling C2 traffic. All HTTP lives in Pro.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, RwLock};
use url::Url;
use wincmd_shared::diagnostics::{
    DiagnosticEvent, DiagnosticLifecycle, DiagnosticOutcome, DiagnosticPrivacyClass,
    DiagnosticRetryability, DiagnosticSeverity,
};
use wincmd_shared::fleet::{
    ClipboardEventReport, ShieldNativeOptions, ShieldPolicyProgress, ShieldPolicyProgressReason,
    ShieldPolicyProgressStage, ShieldStoredSettings,
};

#[path = "fleet_lifecycle_lease.rs"]
pub(crate) mod lifecycle_lease;
#[allow(clippy::duplicate_mod)] // the same file is deliberately included under more than one module path
#[path = "fleet_lifecycle_mutex.rs"]
mod lifecycle_mutex;
#[path = "fleet_removal.rs"]
mod removal;
use removal::PendingRemoval;

#[path = "fleet_startup.rs"]
mod startup;
pub(crate) use startup::resume_from_settings;

#[cfg(test)]
#[path = "fleet_agent_monitor_mirror_tests.rs"]
mod monitor_mirror_tests;

#[cfg(test)]
#[path = "fleet_agent_shield_session_tests.rs"]
mod shield_session_tests;

fn record_fleet_lifecycle(
    operation_id: &str,
    lifecycle: DiagnosticLifecycle,
    outcome: DiagnosticOutcome,
    stage: &str,
    error_code: Option<&str>,
) {
    let stamp = chrono::Utc::now();
    let _ = crate::diagnostics::record(DiagnosticEvent {
        event_id: format!("evt-fleet-{}", stamp.timestamp_millis()),
        operation_id: operation_id.to_string(),
        parent_operation_id: None,
        occurred_at: stamp.to_rfc3339(),
        component: "fleet_agent".into(),
        feature: "fleet".into(),
        action: "policy_sync".into(),
        stage: stage.into(),
        lifecycle,
        outcome,
        error_code: error_code.map(str::to_string),
        severity: if error_code.is_some() {
            DiagnosticSeverity::Warn
        } else {
            DiagnosticSeverity::Info
        },
        retryability: if error_code.is_some() {
            DiagnosticRetryability::Automatic
        } else {
            DiagnosticRetryability::Never
        },
        suggested_next_action: if error_code.is_some() {
            "retry".into()
        } else {
            "none".into()
        },
        duration_ms: None,
        privacy_class: DiagnosticPrivacyClass::LocalSensitive,
        redacted_context: BTreeMap::from([("state".into(), stage.into())]),
    });
}

/// Canonicalize the operator-entered Fleet base URL before it is persisted or
/// handed to Pro.  In particular, a Windows-style accidental extra slash in
/// `http:///host:port` must never become a permanently retrying agent config.
/// Fleet endpoints always live at the origin; accepting paths, credentials,
/// queries, or fragments here would make their later URL construction
/// ambiguous.
fn normalize_fleet_server_url(raw: &str) -> Result<String, String> {
    let input = raw.trim();
    let repaired = ["http", "https"]
        .iter()
        .find_map(|scheme| {
            let prefix = format!("{scheme}:///");
            input
                .strip_prefix(&prefix)
                .map(|rest| format!("{scheme}://{}", rest.trim_start_matches('/')))
        })
        .unwrap_or_else(|| input.to_string());
    let parsed = Url::parse(&repaired)
        .map_err(|_| "Fleet server URL must be a valid http(s) origin.".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("Fleet server URL must be a valid http(s) origin.".to_string());
    }
    Ok(parsed.origin().ascii_serialization())
}

/// Operator-facing rejection for a non-HTTPS Fleet address. The Fleet panel
/// keys its actionable hint on the stable "requires an https:// address"
/// fragment, so keep that wording in sync with FleetConnectView.
const HTTPS_REQUIRED_MESSAGE: &str = "Fleet requires an https:// address (an HTTPS server with post-quantum hybrid TLS). Change http:// to https:// and use the server's HTTPS port.";

fn require_secure_fleet_origin(origin: &str) -> Result<(), String> {
    if !origin.starts_with("https://") {
        return Err(HTTPS_REQUIRED_MESSAGE.into());
    }
    Ok(())
}

/// Only origins already configured for the normal Fleet agent may be staged
/// by the privileged machine-enrollment operation. Invalid optional mesh
/// configuration never prevents ordinary desktop enrollment.
fn enrollment_origins(primary: &str, mesh: Option<&str>) -> Vec<String> {
    let mut origins = vec![primary.to_string()];
    let Some(mesh) = mesh else {
        return origins;
    };
    for raw in mesh.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let Ok(origin) = normalize_fleet_server_url(raw) else {
            return vec![primary.to_string()];
        };
        if !origin.starts_with("https://") {
            return vec![primary.to_string()];
        }
        if !origins.contains(&origin) {
            origins.push(origin);
        }
        if origins.len() > 8 {
            return vec![primary.to_string()];
        }
    }
    origins
}

fn enrollment_transport_profile() -> Option<Value> {
    let mut values = Vec::new();
    for key in wincmd_shared::fleet_transport_profile::ENV_KEYS {
        let value = match std::env::var_os(key) {
            None => None,
            Some(value) => Some(value.into_string().ok()?),
        };
        values.push(value);
    }
    let refs: Vec<Option<&str>> = values.iter().map(|v| v.as_deref()).collect();
    let fingerprint = wincmd_shared::fleet_transport_profile::fingerprint(&refs)?;
    let pins = match std::env::var_os("FLEET_CMD_PIN_SPKI") {
        None => String::new(),
        Some(value) => value.into_string().ok()?,
    };
    if pins.len() > 4096 {
        return None;
    }
    Some(serde_json::json!({"spki_pins":pins, "environment_fingerprint":fingerprint}))
}

/// Runtime fleet status snapshot returned from the Pro side.
/// Mirrors FleetStatus in commander-pro/src/fleet_push.rs.
// Mirrors Pro's FleetStatus; not constructed in the lib build but exercised by tests.
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct FleetStatus {
    pub connected: bool,
    pub device_id: String,
    pub server_url: String,
    pub last_enroll_at: Option<String>,
    pub last_error: Option<String>,
    /// True while Pro's check-in loop is alive and self-healing (connected or
    /// mid a transient-failure retry); false once it has permanently stopped
    /// (never started, disconnected, or a terminal rejection — e.g. this
    /// device was removed/unenrolled server-side). See fleet_push.rs.
    pub retrying: bool,
    /// True while this device's enrollment is still awaiting admin approval:
    /// the server accepts its check-ins (so `connected` is true) but withholds
    /// all config/commands until approved. The Fleet panel shows "Request
    /// submitted — waiting for admin approval" rather than "Enrolled". See
    /// fleet_push.rs FleetStatus.
    #[serde(default)]
    pub pending_approval: bool,
}

// Shared state: when the apply loop detects consecutive Pro-sidecar failures it
// writes the specific transport error here (e.g. "PRO_NOT_INSTALLED: ...",
// "Pro spawn failed: ..."). fleet_status falls back to this string when the
// sidecar is unreachable, so the frontend sees the real reason rather than a
// silent stale status or an opaque generic label.
static SIDECAR_LAST_ERROR: RwLock<Option<String>> = RwLock::new(None);

/// Called by the apply loop on each Pro-sidecar failure.
pub fn set_sidecar_error(msg: String) {
    if let Ok(mut g) = SIDECAR_LAST_ERROR.write() {
        *g = Some(msg);
    }
}

/// Called by the apply loop on success — clears any previously latched error.
pub fn clear_sidecar_error() {
    if let Ok(mut g) = SIDECAR_LAST_ERROR.write() {
        *g = None;
    }
}

/// Read the latched sidecar error (None if healthy).
pub fn sidecar_last_error() -> Option<String> {
    SIDECAR_LAST_ERROR.read().ok().and_then(|g| g.clone())
}

/// Classification of a fleet apply-loop error.
/// KT: only TransportFailure increments the unreachable streak and latches
/// pro_unreachable. PolicyError means Pro is reachable but the epoch cannot
/// be applied for a policy/config reason (no key, bad sig, not newer, etc.) —
/// do NOT escalate unreachable backoff for these.
#[derive(Debug)]
pub enum ApplyError {
    /// Pro sidecar IPC failed — pipe broken, spawn failed, timeout.
    TransportFailure(String),
    /// Pro is reachable but the epoch was rejected for a policy reason.
    PolicyError(String),
}

impl ApplyError {
    pub fn is_transport(&self) -> bool {
        matches!(self, ApplyError::TransportFailure(_))
    }
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApplyError::TransportFailure(s) => write!(f, "{s}"),
            ApplyError::PolicyError(s) => write!(f, "{s}"),
        }
    }
}

/// True if the dispatch error string represents a transport-level failure
/// (pipe dead, spawn failed, timeout) rather than a Pro application error.
/// KT: transport errors from dispatch_paid_command carry well-known prefixes set
/// in sidecar.rs. Pro semantic errors start with "[pro:" and are NOT transport.
fn is_transport_err(e: &str) -> bool {
    // Semantic Pro errors (handled server-side, pipe still alive) are not transport.
    if e.starts_with("[pro:") {
        return false;
    }
    // Known transport-error prefixes from dispatch_paid_command / spawn_pro_session.
    e.starts_with("Pro transport error:")
        || e.starts_with("Pro spawn failed")
        || e.starts_with("Pro response timeout")
        || e.starts_with("Pro reader exited")
        || e.starts_with("pool semaphore closed")
        || e.starts_with("write request:")
        || e.starts_with("PRO_NOT_INSTALLED:")
        || e.contains("pipe")
        || e.contains("spawn")
        || e.contains("timeout")
}

static FLEET_CONNECT_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const RECOVERY_LAB_READY:bool=cfg!(feature="fleet-recovery-lab");
fn require_recovery_lab()->Result<(),String> {
    if !RECOVERY_LAB_READY { return Err("Fleet recovery is unavailable".into()); } Ok(())
}

fn validate_recovery_operator_key(operator_key:&str)->Result<(),String> {
    use base64::{engine::general_purpose::STANDARD,Engine};
    if operator_key.len()!=44 { return Err("Invalid offline operator key".into()); }
    let bytes=STANDARD.decode(operator_key).map_err(|_| "Invalid offline operator key")?;
    if bytes.len()!=32 || STANDARD.encode(&bytes)!=operator_key { return Err("Invalid offline operator key".into()); }
    Ok(())
}

/// Send an independently obtained offline public key to the service, which
/// requires an active local administrator and a native fingerprint prompt.
#[tauri::command]
pub async fn fleet_recovery_pin_operator_key(operator_key:String)->Result<serde_json::Value,String> {
    require_recovery_lab()?;
    crate::license::require_service_feature("fleet")?;
    validate_recovery_operator_key(&operator_key)?;
    crate::svc_client::call("svc.fleet.operator_key.pin",serde_json::json!({"operator_key":operator_key})).await
}

/// Connect this device to a fleet server and persist the config to settings.
///
/// Params: serverUrl, dispatch (bool), signingKeyPub (base64 Ed25519 key).
/// Persists { enabled:true, serverUrl, dispatch, signingKeyPub } to app.fleet
/// then forwards the same values to the running Pro sidecar so the agent
/// starts immediately without requiring an app restart.
#[tauri::command]
pub async fn fleet_connect(
    app: tauri::AppHandle,
    server_url: String,
    dispatch: bool,
    signing_key_pub: String,
    confirmation: Option<String>,
) -> Result<serde_json::Value, String> {
    // Keep the large enrollment future out of Tauri's main-thread command wrapper.
    let outcome = fleet_connect_inner(
        app,
        server_url,
        dispatch,
        signing_key_pub,
        confirmation,
        None,
        None,
    )
    .await?;
    request_shield_retry();
    request_epoch_adoption();
    Ok(outcome.status)
}

/// Submit a signed retirement receipt to the privileged Fleet service.
#[tauri::command]
pub async fn fleet_recovery_stage(retirement_receipt: serde_json::Value) -> Result<serde_json::Value, String> {
    require_recovery_lab()?;
    crate::license::require_service_feature("fleet")?;
    if !retirement_receipt.is_object() || serde_json::to_vec(&retirement_receipt).map_err(|_| "Invalid retirement receipt")?.len() > 8192 {
        return Err("Invalid retirement receipt".into());
    }
    crate::svc_client::call("svc.fleet.recovery.stage", serde_json::json!({"retirement_receipt": retirement_receipt})).await
}

/// Retrieve the signed handoff after Fleet approves the candidate identity.
#[tauri::command]
pub async fn fleet_recovery_handoff(retirement_receipt: serde_json::Value) -> Result<serde_json::Value, String> {
    require_recovery_lab()?;
    crate::license::require_service_feature("fleet")?;
    if !retirement_receipt.is_object() || serde_json::to_vec(&retirement_receipt).map_err(|_| "Invalid retirement receipt")?.len() > 8192 {
        return Err("Invalid retirement receipt".into());
    }
    crate::svc_client::call("svc.fleet.recovery.handoff", serde_json::json!({"retirement_receipt": retirement_receipt})).await
}

/// Complete a reviewed recovery through the privileged service and native consent.
#[tauri::command]
pub async fn fleet_recovery_finish(retirement_receipt: serde_json::Value, handoff: serde_json::Value) -> Result<serde_json::Value, String> {
    require_recovery_lab()?;
    crate::license::require_service_feature("fleet")?;
    if !retirement_receipt.is_object() || !handoff.is_object()
        || serde_json::to_vec(&retirement_receipt).map_err(|_| "Invalid recovery data")?.len() > 8192
        || serde_json::to_vec(&handoff).map_err(|_| "Invalid recovery data")?.len() > 16384 {
        return Err("Invalid recovery data".into());
    }
    crate::svc_client::call("svc.fleet.recovery.finish", serde_json::json!({"retirement_receipt": retirement_receipt, "handoff": handoff})).await
}

/// Resume a previously prepared recovery using protected service state.
#[tauri::command]
pub async fn fleet_recovery_resume() -> Result<serde_json::Value, String> {
    require_recovery_lab()?;
    crate::license::require_service_feature("fleet")?;
    crate::svc_client::call("svc.fleet.recovery.resume", serde_json::json!({})).await
}

/// Repair a missing service trust record for this already-linked device.
/// The caller cannot supply another server, key or device identity. A captured
/// administrator token and a native confirmation are required before the
/// same-device enrollment challenge is requested. This path never asks Fleet
/// to revoke, unenroll, or disconnect the device.
#[tauri::command]
pub async fn fleet_repair_machine_trust(
    app: tauri::AppHandle,
) -> Result<serde_json::Value, String> {
    crate::license::require_service_feature("fleet")?;
    let current = crate::settings::read_settings()?;
    if !current.app.fleet.enabled
        || current.app.fleet.server_url.is_empty()
        || current.app.fleet.signing_key_pub.is_empty()
    {
        return Err("This Windows profile has no linked Fleet identity to repair".into());
    }
    let plan = crate::settings::fleet_enrollment::ConnectionPlan::new(
        &current,
        normalize_fleet_server_url(&current.app.fleet.server_url)?,
        current.app.fleet.dispatch,
        current.app.fleet.signing_key_pub.clone(),
    )?;
    if plan.needs_confirmation() {
        return Err("Fleet identity has changed; use the full confirmed Connect flow".into());
    }
    let prior = crate::svc_client::call("svc.fleet.get_trust", serde_json::json!({})).await?;
    let hybrid = if prior.get("trust").is_some_and(|trust| !trust.is_null()) {
        crate::svc_client::call("svc.fleet.get_hybrid_trust", serde_json::json!({})).await?
    } else {
        Value::Null
    };
    let kind = plan_trust_repair(
        &prior,
        &current.device_id,
        &current.app.fleet.signing_key_pub,
        &hybrid,
    )?;
    // Nothing in the closure below changes the service, settings or agent
    // unless the native confirmation (built from the observed record) passes.
    let new_origin = normalize_fleet_server_url(&current.app.fleet.server_url)?;
    let confirm = {
        let app = app.clone();
        let kind_ref = &kind;
        async move {
            match kind_ref {
                TrustRepairKind::Provision => {
                    crate::authz::native_confirm_fleet_trust_repair(&app).await
                }
                TrustRepairKind::ReplaceStale(expected) => {
                    let prompt = trust_change_prompt(
                        &expected["trust"],
                        expected.get("origins"),
                        &[new_origin],
                    );
                    crate::authz::native_confirm_fleet_trust_change(&app, &prompt).await
                }
            }
        }
    };
    let stale_trust = match &kind {
        TrustRepairKind::Provision => None,
        TrustRepairKind::ReplaceStale(expected) => Some(expected.clone()),
    };
    let outcome = run_after_confirmation(confirm, || {
        fleet_connect_inner(
            app,
            current.app.fleet.server_url,
            current.app.fleet.dispatch,
            current.app.fleet.signing_key_pub,
            None,
            Some(plan.confirmation_binding()),
            stale_trust,
        )
    })
    .await?;
    // The lifecycle lease and connection gate were released when the connect
    // returned; the proof wait below must not hold them.
    if let Some(bridge) = outcome.repair_trust {
        match bridge.await {
            Ok(result) => result?,
            Err(_) => {
                return Err("Machine trust repair was superseded by a newer Fleet connection attempt".into())
            }
        }
    }
    request_shield_retry();
    request_epoch_adoption();
    Ok(outcome.status)
}

/// Run `change` only after `confirm` resolves true; a refusal returns the
/// cancellation error and never starts the change.
async fn run_after_confirmation<T, F, Fut>(
    confirm: impl std::future::Future<Output = bool>,
    change: F,
) -> Result<T, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    refuse_unless_confirmed(confirm.await)?;
    change().await
}

/// Turn remote command dispatch on or off for this already-linked device
/// without enrolling again. Same entitlement, serialization and native
/// confirmation rules as Connect (a managed-dispatch change needs the native
/// confirmation); enabling requires the Fleet signing key already saved at
/// Connect, because dispatch only executes commands that key verifies.
#[tauri::command]
pub async fn fleet_set_dispatch(
    app: tauri::AppHandle,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    lifecycle_lease::run(Box::pin(fleet_set_dispatch_locked(app, enabled))).await
}

/// Refuse a dispatch change this device cannot honour; pure for testing.
fn dispatch_change_precheck(
    settings: &crate::settings::AppSettings,
    enabled: bool,
) -> Result<(), String> {
    let fleet = &settings.app.fleet;
    if !fleet.enabled || fleet.server_url.is_empty() {
        return Err("This Windows profile has no linked Fleet connection; connect to Fleet first".into());
    }
    if enabled && fleet.signing_key_pub.is_empty() {
        return Err("Remote command dispatch needs the Fleet signing key. No key is saved for this connection; use Change Fleet server to reconnect with the key.".into());
    }
    Ok(())
}

async fn fleet_set_dispatch_locked(
    app: tauri::AppHandle,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    // Turning dispatch OFF must always be possible, even after the Fleet
    // entitlement lapsed; only turning it ON needs the service feature.
    if enabled {
        crate::license::require_service_feature("fleet")?;
    }
    let _connection = FLEET_CONNECT_GATE
        .try_lock()
        .map_err(|_| "A Fleet connection change is already in progress".to_string())?;
    crate::settings::invalidate_cache();
    let current = crate::settings::read_settings()?;
    dispatch_change_precheck(&current, enabled)?;
    if current.app.fleet.dispatch == enabled {
        return Ok(serde_json::json!({"dispatch": enabled, "changed": false}));
    }
    let server_url = normalize_fleet_server_url(&current.app.fleet.server_url)?;
    require_secure_fleet_origin(&server_url)?;
    let plan = crate::settings::fleet_enrollment::ConnectionPlan::new(
        &current,
        server_url.clone(),
        enabled,
        current.app.fleet.signing_key_pub.clone(),
    )?;
    // Enabling execution of remote commands, and any managed-policy change,
    // needs an explicit native confirmation that says what is being changed.
    let confirmed = if plan.needs_confirmation() || enabled {
        if !crate::authz::native_confirm_fleet_dispatch_change(&app, enabled).await {
            return Err("Changing remote command dispatch requires native confirmation.".into());
        }
        true
    } else {
        false
    };
    let committed = plan.commit(confirmed)?;
    let mesh = std::env::var("FLEET_MESH_ENDPOINTS").ok();
    let origins = enrollment_origins(&server_url, mesh.as_deref());
    // "resume" keeps the existing enrollment identity; no new challenge or
    // explicit enrollment is requested.
    let configure = |dispatch: bool| {
        crate::sidecar::dispatch_paid_command(
            "fleet_agent_configure",
            serde_json::json!({
                "serverUrl": committed.app.fleet.server_url,
                "dispatch": dispatch,
                "signingKeyPub": committed.app.fleet.signing_key_pub,
                "deviceId": committed.device_id,
                "meshEndpoints": origins.iter().skip(1).collect::<Vec<_>>(),
                "enrollmentIntent": "resume",
            }),
        )
    };
    let mut applied = configure(enabled).await;
    if applied.is_err() && !enabled {
        // Safe direction: try again before reporting that the running agent
        // may still be dispatching.
        applied = configure(false).await;
    }
    match (applied, enabled) {
        (Ok(status), _) => Ok(serde_json::json!({
            "dispatch": enabled, "changed": true, "agentReconfigured": true, "status": status
        })),
        (Err(_), false) => {
            crate::log_message_src(
                "warn",
                "core",
                "[Fleet] dispatch saved OFF but the running agent could not be reconfigured",
            );
            // Saved OFF is authoritative (the next agent start honours it);
            // the caller must tell the user the running agent is unconfirmed.
            Ok(serde_json::json!({
                "dispatch": false, "changed": true, "agentReconfigured": false
            }))
        }
        (Err(error), true) => {
            // Never leave "saved ON" with an agent that may not have it: roll
            // the saved value back and make a best-effort OFF.
            let _ = crate::settings::patch_settings(
                serde_json::json!({"app": {"fleet": {"dispatch": false}}}),
            );
            let _ = configure(false).await;
            Err(format!("Remote command dispatch was not enabled: {error}"))
        }
    }
}

#[derive(Debug, PartialEq)]
enum TrustRepairKind {
    /// No machine trust record exists: provision it.
    Provision,
    /// A record exists for this device and signer but is stale (a different
    /// enrollment generation and/or origin): replace exactly this record and
    /// origin set, `{"trust": .., "origins": [..]}`, as the user saw them.
    ReplaceStale(Value),
}

/// Decide what a trust repair may do from the service's observed state.
/// Refuses anything other than the same device and signer, and any machine
/// that already holds hybrid trust.
fn plan_trust_repair(
    prior: &Value,
    device_id: &str,
    signer_key: &str,
    hybrid: &Value,
) -> Result<TrustRepairKind, String> {
    let trust = prior
        .get("trust")
        .ok_or("Fleet service trust response is incomplete")?;
    if trust.is_null() {
        return Ok(TrustRepairKind::Provision);
    }
    if signer_key.is_empty()
        || trust.get("device_id").and_then(Value::as_str) != Some(device_id)
        || trust.get("signer_key").and_then(Value::as_str) != Some(signer_key)
    {
        return Err(
            "Machine Fleet trust belongs to a different device or signer; use the full confirmed Connect flow"
                .into(),
        );
    }
    if hybrid.get("hybrid_trust").is_none_or(|value| !value.is_null()) {
        return Err("Machine Fleet trust uses hybrid enrollment and cannot be repaired here".into());
    }
    Ok(TrustRepairKind::ReplaceStale(
        replace_expectation(Some(trust), Some(prior)).ok_or("Fleet service trust response is incomplete")?,
    ))
}

fn refuse_unless_confirmed(confirmed: bool) -> Result<(), String> {
    if confirmed {
        Ok(())
    } else {
        Err("Machine trust repair was cancelled".into())
    }
}

/// Exactly what a confirmed replacement may supersede: the observed trust
/// record together with the origin set bound to it.
fn replace_expectation(trust: Option<&Value>, prior: Option<&Value>) -> Option<Value> {
    let trust = trust?;
    let origins = prior
        .and_then(|reply| reply.get("origins"))
        .cloned()
        .unwrap_or_else(|| serde_json::json!([]));
    Some(serde_json::json!({"trust": trust, "origins": origins}))
}

/// Origins a trust replacement binds. The `FLEET_MESH_ENDPOINTS` environment
/// is not covered by the enrollment proof or by the confirmation, so a
/// replacement binds only the requested server origin.
fn replacement_origins(primary: &str, mesh: Option<&str>, replacing: bool) -> Vec<String> {
    if replacing {
        vec![primary.to_string()]
    } else {
        enrollment_origins(primary, mesh)
    }
}

/// Native prompt text naming what is replaced and what it is replaced by,
/// built only from the observed service record and the requested origins.
fn trust_change_prompt(previous: &Value, previous_origins: Option<&Value>, new_origins: &[String]) -> String {
    let field = |name: &str| previous.get(name).and_then(Value::as_str).unwrap_or("unknown");
    let generation: String = field("enrollment_generation").chars().take(8).collect();
    let old_origins = previous_origins
        .and_then(Value::as_array)
        .map(|origins| origins.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
        .filter(|joined| !joined.is_empty())
        .unwrap_or_else(|| "none recorded".to_string());
    format!(
        "Replace this machine's Fleet trust record?\n\nCurrently trusted: server {old_origins}; organization {org}; device {device}; enrollment {generation}\u{2026}\nReplaced by: server {new_origins}; the same device and signing key; a new enrollment issued by that server.\n\nIt is replaced only if the server reports the same organization ({org}); otherwise nothing is replaced. Your device is not asked to leave Fleet.",
        org = field("org_id"),
        device = field("device_id"),
        new_origins = new_origins.join(", "),
    )
}

/// Read-only machine trust visibility for the already-linked device card.
/// The service supplies only a boolean, never the signing key or proof.
#[tauri::command]
pub async fn fleet_machine_trust_status() -> Result<serde_json::Value, String> {
    let response = crate::svc_client::call("svc.fleet.get_policy", serde_json::json!({})).await?;
    let trust_bound = response
        .get("trust_bound")
        .and_then(Value::as_bool)
        .ok_or("Fleet service trust status is unavailable")?;
    let settings = crate::settings::read_settings()?;
    let shield_policy_status = shield_profile_status(&settings, &response);
    // Comparing needs the privileged trust read and the agent's proof; either
    // may be unavailable (non-elevated dev app, agent not running), in which
    // case the answer is unknown rather than a mismatch.
    let trust_matches_agent = if trust_bound && crate::sidecar::fleet_agent_session_epoch() > 0 {
        // Bounded, and only once this app has already started the agent: this
        // 15 s status poll must neither hang on a slow service nor launch Pro.
        let probe = async {
            let service = crate::svc_client::call("svc.fleet.get_trust", serde_json::json!({}))
                .await
                .ok()?;
            let agent =
                crate::sidecar::dispatch_paid_command("fleet_agent_enrollment_trust", Value::Null)
                    .await
                    .ok()?;
            trust_matches_agent_proof(&service, &agent)
        };
        tokio::time::timeout(SERVICE_ENROLLMENT_PROBE_TIMEOUT, probe)
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    Ok(serde_json::json!({
        "trustBound": trust_bound,
        "shieldPolicyStatus": shield_policy_status,
        "shieldLocalUnbound": service_confirms_local_shield_unbound(&response),
        "trustMatchesAgent": trust_matches_agent,
    }))
}

/// Does the service's stored trust describe the enrollment the running agent
/// holds? `None` when either side has no comparable record.
fn trust_matches_agent_proof(service: &Value, agent: &Value) -> Option<bool> {
    let stored = service.get("trust").filter(|trust| !trust.is_null())?;
    let held = agent.get("trust").filter(|trust| !trust.is_null())?;
    let generation = held.get("enrollment_generation").and_then(Value::as_str)?;
    held.get("device_id").and_then(Value::as_str)?;
    Some(
        ["org_id", "device_id", "signer_key", "enrollment_generation"]
            .iter()
            .all(|field| {
                stored.get(*field).and_then(Value::as_str).is_some()
                    && stored.get(*field) == held.get(*field)
            })
            && !generation.is_empty(),
    )
}

fn shield_profile_status(
    settings: &crate::settings::AppSettings,
    response: &Value,
) -> &'static str {
    if response.get("trust_bound").and_then(Value::as_bool) != Some(true) {
        return "unverified";
    }
    match verify_shield_profile_against_service(settings, response) {
        Ok(()) => "verified",
        Err(error) if error == "protected Fleet Shield configuration is unavailable" => {
            "effective_config_unavailable"
        }
        Err(_) => "unverified",
    }
}

fn repair_connection_matches(
    plan: &crate::settings::fleet_enrollment::ConnectionPlan,
    expected_binding: &str,
) -> bool {
    !plan.needs_confirmation() && plan.confirmation_binding() == expected_binding
}

/// A connect attempt held on the heap. Returning this (rather than an
/// `async fn` future) makes the boxing part of the function's type, so a
/// caller cannot embed the large connect state machine by value.
type ConnectFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<ConnectOutcome, String>> + Send>>;

fn fleet_connect_inner(
    app: tauri::AppHandle,
    server_url: String,
    dispatch: bool,
    signing_key_pub: String,
    confirmation: Option<String>,
    repair_expected_binding: Option<String>,
    stale_trust_to_replace: Option<Value>,
) -> ConnectFuture {
    // The lifecycle lease moves its operation onto a blocking-pool thread
    // (2 MiB stack) and polls it inside `block_on`, so the connect state
    // machine stays on the heap (lease::run_with boxes it again for any
    // other caller).
    Box::pin(async move {
        lifecycle_lease::run(Box::pin(fleet_connect_inner_locked(
            app,
            server_url,
            dispatch,
            signing_key_pub,
            confirmation,
            repair_expected_binding,
            stale_trust_to_replace,
        )))
        .await
    })
}

async fn fleet_connect_inner_locked(
    app: tauri::AppHandle,
    server_url: String,
    dispatch: bool,
    signing_key_pub: String,
    confirmation: Option<String>,
    repair_expected_binding: Option<String>,
    stale_trust_to_replace: Option<Value>,
) -> Result<ConnectOutcome, String> {
    crate::license::require_service_feature("fleet")?;
    let _connection = FLEET_CONNECT_GATE
        .try_lock()
        .map_err(|_| "A Fleet connection change is already in progress".to_string())?;
    let server_url = normalize_fleet_server_url(&server_url)?;
    require_secure_fleet_origin(&server_url)?;
    // A failed read cannot prove this device is unenrolled.
    crate::settings::invalidate_cache();
    let current = crate::settings::read_settings()?;
    let plan = crate::settings::fleet_enrollment::ConnectionPlan::new(
        &current,
        server_url.clone(),
        dispatch,
        signing_key_pub.clone(),
    )?;
    if repair_expected_binding
        .as_deref()
        .is_some_and(|binding| !repair_connection_matches(&plan, binding))
    {
        return Err("Fleet identity changed during machine trust repair; retry".into());
    }
    // Read the service's current trust record first, so any native prompt can
    // name exactly what would be replaced. A previously interrupted first
    // enrollment can leave app settings committed while service trust is
    // still absent; an elevated reconnect may finish that provision.
    let prior = if repair_expected_binding.is_some() {
        Some(crate::svc_client::call("svc.fleet.get_trust", serde_json::json!({})).await?)
    } else {
        tokio::time::timeout(
            SERVICE_ENROLLMENT_PROBE_TIMEOUT,
            crate::svc_client::call("svc.fleet.get_trust", serde_json::json!({})),
        )
        .await
        .ok()
        .and_then(Result::ok)
    };
    if prior
        .as_ref()
        .is_some_and(|reply| reply.get("trust").is_none())
    {
        return Err("Fleet service trust response is incomplete".into());
    }
    let previous_trust = prior
        .as_ref()
        .and_then(|reply| reply.get("trust"))
        .filter(|value| !value.is_null())
        .cloned();
    if repair_expected_binding.is_some() {
        let observed = replace_expectation(previous_trust.as_ref(), prior.as_ref());
        match (&stale_trust_to_replace, &observed) {
            (None, Some(_)) => {
                return Err("Machine Fleet trust changed during repair; retry".into())
            }
            // The user confirmed replacing exactly this observed record and
            // origin set; anything else aborts before any change is made.
            (Some(expected), actual) if actual.as_ref() != Some(expected) => {
                return Err("Machine Fleet trust changed during repair; retry".into())
            }
            _ => {}
        }
    }
    // Replacing held trust: a stale-trust repair, or a Connect whose
    // confirmed identity change (server or key) meets an existing record.
    let replacing_trust = stale_trust_to_replace.is_some()
        || (repair_expected_binding.is_none()
            && previous_trust.is_some()
            && plan.allows_trust_replacement());
    let mesh = std::env::var("FLEET_MESH_ENDPOINTS").ok();
    let origins = replacement_origins(&server_url, mesh.as_deref(), replacing_trust);
    let confirmed = if plan.needs_confirmation() {
        let confirmed = if replacing_trust && repair_expected_binding.is_none() {
            // The generic re-enroll prompt never authorizes replacing SYSTEM
            // machine trust: always show what is replaced, even when a
            // confirmation token was also presented.
            let token_ok = confirmation.as_deref().is_none_or(|token| {
                crate::authz::consume(
                    token,
                    crate::authz::DestructiveAction::FleetReenroll,
                    &plan.confirmation_binding(),
                )
                .is_ok()
            });
            let prompt = trust_change_prompt(
                previous_trust.as_ref().unwrap_or(&Value::Null),
                prior.as_ref().and_then(|reply| reply.get("origins")),
                &origins,
            );
            token_ok && crate::authz::native_confirm_fleet_trust_change(&app, &prompt).await
        } else {
            match confirmation.as_deref() {
                Some(token) => crate::authz::consume(
                    token,
                    crate::authz::DestructiveAction::FleetReenroll,
                    &plan.confirmation_binding(),
                )
                .is_ok(),
                None => {
                    crate::authz::native_confirm_action(
                        &app,
                        crate::authz::DestructiveAction::FleetReenroll,
                    )
                    .await
                }
            }
        };
        if !confirmed {
            return Err("Re-enrolling this device or changing managed dispatch requires native confirmation.".into());
        }
        true
    } else {
        false
    };
    if let (Some(expected), true) = (stale_trust_to_replace.as_ref(), repair_expected_binding.is_some()) {
        // The agent already holds its enrollment: refuse a different
        // organization, device or signer now, before settings or the agent
        // change. (An ordinary Connect to a new server cannot know its
        // organization yet; that is enforced before the service is changed.)
        let held =
            crate::sidecar::dispatch_paid_command("fleet_agent_enrollment_trust", Value::Null)
                .await
                .map_err(|_| "The Fleet agent has no enrollment to bind to machine trust; nothing was changed".to_string())?;
        let held_trust = held.get("trust").filter(|trust| !trust.is_null()).ok_or(
            "The Fleet agent has no enrollment to bind to machine trust; nothing was changed",
        )?;
        repair_replacement_allowed(&expected["trust"], held_trust)?;
    }
    let transport_profile = enrollment_transport_profile();
    let origin_binding_matches = prior
        .as_ref()
        .and_then(|value| value.get("origins"))
        .and_then(Value::as_array)
        .is_some_and(|stored| {
            stored.len() == origins.len()
                && stored
                    .iter()
                    .zip(&origins)
                    .all(|(a, b)| a.as_str() == Some(b.as_str()))
        });
    let challenge_required =
        prior.is_some() && (plan.needs_service_challenge() || previous_trust.is_none());
    let transport_binding_matches = prior
        .as_ref()
        .and_then(|value| value.get("transport_profile"))
        == transport_profile.as_ref();
    let service_disabled = prior
        .as_ref()
        .and_then(|value| value.get("service_enabled"))
        .and_then(Value::as_bool)
        == Some(false);
    let needs_challenge = challenge_required
        || stale_trust_to_replace.is_some()
        || (prior.is_some()
            && transport_profile.is_some()
            && (service_disabled || !origin_binding_matches || !transport_binding_matches));
    let service_challenge = if needs_challenge {
        if challenge_required && previous_trust.is_some() && !plan.allows_trust_replacement() {
            return Err(
                "This machine already has Fleet trust; a confirmed re-enrollment is required"
                    .into(),
            );
        }
        let request = crate::svc_client::call(
            "svc.fleet.begin_enrollment",
            serde_json::json!({
                "device_id": current.device_id,
                "signer_key": signing_key_pub,
                "origins": origins,
                "transport_profile": transport_profile,
            }),
        );
        let reply = if repair_expected_binding.is_some() {
            Some(request.await?)
        } else {
            tokio::time::timeout(SERVICE_ENROLLMENT_PROBE_TIMEOUT, request)
                .await
                .ok()
                .and_then(Result::ok)
        };
        let challenge = reply
            .as_ref()
            .and_then(|value| value.get("challenge"))
            .and_then(Value::as_str)
            .filter(|value| {
                uuid::Uuid::parse_str(value)
                    .ok()
                    .is_some_and(|id| id.to_string() == *value)
            })
            .map(str::to_owned);
        if repair_expected_binding.is_some() && challenge.is_none() {
            return Err("Fleet service enrollment challenge is invalid".into());
        }
        // The service keeps one pending challenge. Only once this attempt owns
        // a fresh one is an earlier attempt's trust wait stale; if the service
        // never answered, the earlier challenge is still valid and its wait
        // must keep running.
        supersede_trust_bridge(challenge.is_some());
        challenge.map(|value| (value, previous_trust))
    } else {
        None
    };
    // Recheck the observed authority under the settings lock before persisting.
    let committed = plan.commit(confirmed)?;
    // Enrolling after launch must not wait for a restart to start applying policy.
    crate::ensure_fleet_apply_loop();
    // A newly authorized connection supersedes any in-memory removal retry.
    *pending_removal()
        .lock()
        .map_err(|_| "Fleet removal state is unavailable")? = None;
    let mut args = serde_json::json!({
        "serverUrl": committed.app.fleet.server_url,
        "dispatch": committed.app.fleet.dispatch,
        "signingKeyPub": committed.app.fleet.signing_key_pub,
        "deviceId": committed.device_id,
        "meshEndpoints": origins.iter().skip(1).collect::<Vec<_>>(),
        "enrollmentIntent": if repair_expected_binding.is_some() { "resume" } else { "explicit_connect" },
    });
    if let Some((challenge, _)) = &service_challenge {
        args["shieldProgressChallenge"] = Value::String(challenge.clone());
    }
    let status = crate::sidecar::dispatch_paid_command("fleet_agent_configure", args).await?;
    let mut repair_trust = None;
    if let Some((_, previous_trust)) = service_challenge {
        let pending = PendingTrust {
            device_id: committed.device_id.clone(),
            signer_key: signing_key_pub.clone(),
            previous_trust,
            // An ordinary Connect replaces held trust only when the user's
            // native confirmation covered an identity change (server or key);
            // a stale-trust repair carries its own fresh confirmation.
            confirmed_identity_change: stale_trust_to_replace.is_some()
                || (repair_expected_binding.is_none()
                    && plan.allows_trust_replacement()
                    && confirmed),
            same_org_required: replacing_trust,
        };
        let bridge = spawn_trust_bridge(pending);
        if repair_expected_binding.is_some() {
            // The caller awaits this only after the lifecycle lease and
            // connection gate are released: the proof wait can take a minute.
            repair_trust = Some(bridge);
        }
    }
    Ok(ConnectOutcome {
        status,
        repair_trust,
    })
}

/// Result of a connect attempt. `repair_trust` is the still-running machine
/// trust wait of a repair, to be awaited outside the lifecycle lease.
struct ConnectOutcome {
    status: serde_json::Value,
    repair_trust: Option<tokio::task::JoinHandle<Result<(), String>>>,
}

/// Everything the trust bridge needs, bound to one enrollment attempt (its
/// device, signer and the service's pending challenge it was started under).
struct PendingTrust {
    device_id: String,
    signer_key: String,
    previous_trust: Option<Value>,
    confirmed_identity_change: bool,
    /// A stale-trust repair may refresh the generation/origin of the same
    /// device, signer and organization, never move to another organization.
    same_org_required: bool,
}

/// Wait for Pro's enrollment proof and hand it to the service, in the
/// background, registered so a newer attempt (which supersedes the service's
/// single pending challenge) cancels it. The outcome is logged and kept as a
/// closed-vocabulary code for the Fleet status, so a failed bridge is never
/// silent.
fn spawn_trust_bridge(pending: PendingTrust) -> tokio::task::JoinHandle<Result<(), String>> {
    // Each attempt owns the error slot: a result from an older, superseded
    // task must never overwrite what a newer attempt cleared or recorded.
    let attempt = TRUST_BRIDGE_ATTEMPT.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    set_trust_bridge_error(None);
    let handle = tokio::spawn(async move {
        let result = establish_service_enrollment_trust(
            &pending.device_id,
            &pending.signer_key,
            pending.previous_trust,
            pending.confirmed_identity_change,
            pending.same_org_required,
        )
        .await;
        record_trust_bridge_result(attempt, &result);
        result
    });
    register_trust_bridge(handle.abort_handle());
    handle
}

static TRUST_BRIDGE_ATTEMPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TRUST_BRIDGE_ERROR: RwLock<Option<&'static str>> = RwLock::new(None);

fn set_trust_bridge_error(code: Option<&'static str>) {
    if let Ok(mut slot) = TRUST_BRIDGE_ERROR.write() {
        *slot = code;
    }
}

/// Closed vocabulary shown by the Fleet panel (never free text).
pub(crate) fn trust_bridge_error() -> Option<&'static str> {
    TRUST_BRIDGE_ERROR.read().ok().and_then(|slot| *slot)
}

fn trust_bridge_error_code(error: &str) -> &'static str {
    if error.starts_with("A confirmed Fleet identity change is required") {
        "identity_change_unconfirmed"
    } else if error.starts_with("Fleet machine trust replacement refused") {
        "replacement_refused"
    } else if let Some(code) = error.strip_prefix(TRUST_REJECTED_PREFIX) {
        SERVICE_TRUST_REJECTIONS
            .iter()
            .find(|known| **known == code)
            .copied()
            .unwrap_or("service_rejected")
    } else if error.starts_with("Fleet enrollment could not establish machine trust") {
        "proof_timeout"
    } else {
        "other"
    }
}

fn record_trust_bridge_result(attempt: u64, result: &Result<(), String>) {
    if TRUST_BRIDGE_ATTEMPT.load(std::sync::atomic::Ordering::SeqCst) != attempt {
        return; // superseded by a newer attempt
    }
    match result {
        Ok(()) => {
            set_trust_bridge_error(None);
            // Trust now matches the agent; do not wait out a long back-off.
            request_shield_retry();
            request_epoch_adoption();
        }
        Err(error) => {
            let code = trust_bridge_error_code(error);
            set_trust_bridge_error(Some(code));
            crate::log_message_src(
                "warn",
                "core",
                &format!("[FleetTrust] machine trust bridge failed: {code}"),
            );
        }
    }
}

/// A stale-trust repair may refresh generation and origin only: device,
/// signer and organization must be those of the record being replaced.
fn repair_replacement_allowed(previous: &Value, replacement: &Value) -> Result<(), String> {
    for field in ["device_id", "signer_key", "org_id"] {
        let before = previous.get(field).and_then(Value::as_str);
        if before.is_none() || before != replacement.get(field).and_then(Value::as_str) {
            return Err(
                "Fleet machine trust replacement refused: device, signer or organization differs"
                    .into(),
            );
        }
    }
    Ok(())
}

/// The privileged service probes are optional for an ordinary connect, so a
/// missing or slow service must not stall it. 100 ms was shorter than a cold
/// pipe connect plus the service's durable write, which silently dropped the
/// challenge and left the device enrolled without machine trust.
const SERVICE_ENROLLMENT_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
/// Pro's first enrollment may take up to 30 s; wait for its proof (500 ms apart).
const TRUST_PROOF_ATTEMPTS: usize = 120;

static TRUST_BRIDGE: Mutex<Option<tokio::task::AbortHandle>> = Mutex::new(None);

fn register_trust_bridge(next: tokio::task::AbortHandle) {
    let mut slot = TRUST_BRIDGE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(previous) = slot.replace(next) {
        previous.abort();
    }
}

/// Stop any background machine-trust wait from an earlier attempt, once a
/// newer attempt owns the service's (superseding) challenge.
fn cancel_trust_bridge() {
    let mut slot = TRUST_BRIDGE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(previous) = slot.take() {
        previous.abort();
    }
}

/// Cancel an earlier attempt's trust wait only when this attempt now owns a
/// fresh service challenge (`owns_challenge`); otherwise the earlier challenge
/// is still the service's pending one and its wait must keep running.
fn supersede_trust_bridge(owns_challenge: bool) {
    if owns_challenge {
        cancel_trust_bridge();
    }
}

fn service_enrollment_action(
    previous: Option<&Value>,
    replacement: &Value,
    confirmed_identity_change: bool,
) -> Result<Option<&'static str>, String> {
    match previous {
        None => Ok(Some("svc.fleet.provision_trust")),
        Some(previous) if previous == replacement => Ok(None),
        Some(_) if confirmed_identity_change => Ok(Some("svc.fleet.replace_trust")),
        Some(_) => {
            Err("A confirmed Fleet identity change is required to replace machine trust".into())
        }
    }
}

/// Closed set of reasons the service gives when it refuses a trust change.
const SERVICE_TRUST_REJECTIONS: [&str; 11] = [
    "binding_changed",
    "generation_must_change",
    "hybrid_replacement_required",
    "already_provisioned",
    "recovery_pending",
    "not_provisioned",
    "invalid_proof",
    "enrollment_not_started",
    "enrollment_binding_mismatch",
    "invalid_origin",
    "service_rejected",
];
/// Rejections no amount of waiting for the agent can change.
const FINAL_TRUST_REJECTIONS: [&str; 6] = [
    "binding_changed",
    "generation_must_change",
    "hybrid_replacement_required",
    "already_provisioned",
    "recovery_pending",
    "not_provisioned",
];
const TRUST_REJECTED_PREFIX: &str = "Fleet service rejected machine trust: ";

/// The service's refusal reason from a failed call, mapped into the closed
/// set; `None` for transport failures (which are simply retried).
fn service_trust_rejection(error: &str) -> Option<&'static str> {
    let rest = error.strip_prefix("service rejected request: fleet_policy_rejected (")?;
    let code = rest.split(')').next()?;
    Some(
        SERVICE_TRUST_REJECTIONS
            .iter()
            .find(|known| **known == code)
            .copied()
            .unwrap_or("service_rejected"),
    )
}

async fn establish_service_enrollment_trust(
    device_id: &str,
    signer_key: &str,
    previous_trust: Option<Value>,
    confirmed_identity_change: bool,
    same_org_required: bool,
) -> Result<(), String> {
    let mut last_rejection: Option<&'static str> = None;
    for _ in 0..TRUST_PROOF_ATTEMPTS {
        if let Ok(proof) =
            crate::sidecar::dispatch_paid_command("fleet_agent_enrollment_trust", Value::Null).await
        {
            if let Some(replacement) = proof.get("trust") {
                if replacement.get("device_id").and_then(Value::as_str) == Some(device_id)
                    && replacement.get("signer_key").and_then(Value::as_str) == Some(signer_key)
                    && replacement
                        .get("org_id")
                        .and_then(Value::as_str)
                        .is_some_and(|v| !v.is_empty())
                    && replacement
                        .get("enrollment_generation")
                        .and_then(Value::as_str)
                        .is_some_and(|v| uuid::Uuid::parse_str(v).is_ok())
                    && proof.get("signature").and_then(Value::as_str).is_some()
                {
                    if let (true, Some(previous)) = (same_org_required, previous_trust.as_ref()) {
                        repair_replacement_allowed(previous, replacement)?;
                    }
                    let call = match service_enrollment_action(
                        previous_trust.as_ref(),
                        replacement,
                        confirmed_identity_change,
                    )? {
                        None => crate::svc_client::call("svc.fleet.bind_origins", proof.clone()).await,
                        Some("svc.fleet.provision_trust") => {
                            crate::svc_client::call("svc.fleet.provision_trust", proof.clone()).await
                        }
                        Some("svc.fleet.replace_trust") => {
                            crate::svc_client::call(
                                "svc.fleet.replace_trust",
                                serde_json::json!({
                                    "previous": previous_trust,
                                    "replacement": replacement,
                                    "signature": proof["signature"],
                                }),
                            )
                            .await
                        }
                        Some(_) => unreachable!(),
                    };
                    match call {
                        Ok(_) => return Ok(()),
                        Err(error) => {
                            if let Some(code) = service_trust_rejection(&error) {
                                last_rejection = Some(code);
                                if FINAL_TRUST_REJECTIONS.contains(&code) {
                                    return Err(format!("{TRUST_REJECTED_PREFIX}{code}"));
                                }
                            }
                        }
                    }
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    match last_rejection {
        Some(code) => Err(format!("{TRUST_REJECTED_PREFIX}{code}")),
        None => Err("Fleet enrollment could not establish machine trust; retry after the agent connects".into()),
    }
}

/// Query the running fleet agent's status (connected, deviceId, lastEnrollAt,
/// lastError). Purely a status read — no side effects, no settings writes.
///
/// This intentionally is not a service-operation gate. The enrolled device's
/// agent session is shared machine state, whereas the UI's app.fleet setting
/// belongs to the signed-in Windows user. An administrator needs truthful
/// read-only link state even when that user's settings contain no Fleet block.
/// It exposes no check-in secret, signing key, or configuration mutation.
/// When Pro is unreachable, falls back to a synthetic status that surfaces the
/// specific transport error so the frontend never shows stale/empty state silently.
#[tauri::command]
pub async fn fleet_status() -> Result<serde_json::Value, String> {
    let cleanup_pending = pending_removal()
        .lock()
        .map(|pending| pending.is_some())
        .unwrap_or(false);
    match crate::sidecar::dispatch_paid_command("fleet_agent_status", serde_json::Value::Null).await
    {
        Ok(mut v) => {
            // Pro responded — merge any latched error (or clear it if Pro is ok).
            if let Some(err) = sidecar_last_error() {
                if let Some(obj) = v.as_object_mut() {
                    obj.entry("lastError")
                        .or_insert_with(|| serde_json::Value::String(err));
                }
            }
            if let Some(object) = v.as_object_mut() {
                object.insert("cleanupPending".into(), Value::Bool(cleanup_pending));
                object.insert(
                    "trustBridgeError".into(),
                    trust_bridge_error().map_or(Value::Null, |code| Value::String(code.into())),
                );
                object.insert(
                    "epochAdoptionIssue".into(),
                    epoch_adoption_issue().map_or(Value::Null, |code| Value::String(code.into())),
                );
            }
            Ok(v)
        }
        Err(e) => {
            // Pro sidecar is unreachable — synthesize a status struct so the UI
            // sees "disconnected + <specific reason>" instead of an error toast.
            // KT: prefer the latched apply-loop error (already includes a fail
            // streak) but fall back to THIS call's own dispatch error text (e.g.
            // "PRO_NOT_INSTALLED: ...", "Pro spawn failed: ...") rather than the
            // opaque "pro_unreachable" — the real reason is already specific.
            let last_err = sidecar_last_error().unwrap_or(e);
            Ok(serde_json::json!({
                "connected": false,
                "deviceId": "",
                "serverUrl": "",
                "lastEnrollAt": null,
                "lastError": last_err,
                "cleanupPending": cleanup_pending,
            }))
        }
    }
}

/// Historical observation for the service's machine trust, if its device ID
/// matches. This does not establish that its enrollment matches the agent's.
#[tauri::command]
pub async fn fleet_service_contact_status(device_id: String) -> Result<serde_json::Value, String> {
    let result = crate::svc_client::call(
        "svc.fleet.contact_observation",
        serde_json::json!({"operation":"get"}),
    )
    .await?;
    Ok(bound_service_contact_status(&device_id, &result))
}

fn bound_service_contact_status(device_id: &str, result: &serde_json::Value) -> serde_json::Value {
    if result.get("deviceId").and_then(serde_json::Value::as_str) != Some(device_id) {
        return serde_json::json!({"observation":null});
    }
    serde_json::json!({"observation":result.get("observation"), "serviceReachability":result.get("service_reachability")})
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteCommandStateUpdate {
    command_id: String,
    catalog_id: String,
    #[serde(default)]
    payload: Value,
}

fn privacy_remote_path(key: &str) -> Option<&'static str> {
    match key {
        "telemetry" => Some("privacy.telemetry.windowsDisabled"),
        "clipboardHistory" => Some("privacy.clipboard.historyDisabled"),
        "cloudClipboard" => Some("privacy.clipboard.cloudSyncDisabled"),
        "recentFiles" => Some("privacy.tracking.recentFilesDisabled"),
        "jumpLists" => Some("privacy.tracking.jumpListsDisabled"),
        "thumbnailCache" => Some("privacy.tracking.thumbnailCacheDisabled"),
        "activity" => Some("privacy.telemetry.activityHistoryDisabled"),
        "location" => Some("privacy.telemetry.locationTrackingDisabled"),
        "suggestions" => Some("privacy.telemetry.windowsSuggestionsDisabled"),
        "lockScreenPrivacy" => Some("privacy.lockscreen.privacyDisabled"),
        "recallSnapshots" => Some("privacy.tracking.recallSnapshotsDisabled"),
        "typingInsights" => Some("privacy.tracking.typingInsightsDisabled"),
        "internetComm" => Some("privacy.internetCommunication.restrictedEnabled"),
        "advertisingId" => Some("privacy.tracking.advertisingIdDisabled"),
        "tailoredExp" => Some("privacy.tracking.tailoredExperiencesDisabled"),
        "officeLog" => Some("privacy.tracking.officeLoggingDisabled"),
        "diagTracing" => Some("privacy.tracking.diagnosticEventTracingDisabled"),
        "hideQuickAccessRecent" => Some("privacy.tracking.quickAccessRecentDisabled"),
        "hideQuickAccessFrequent" => Some("privacy.tracking.quickAccessFrequentDisabled"),
        "hideRunMRU" => Some("privacy.tracking.runMruDisabled"),
        "disableSearchHistory" => Some("privacy.tracking.searchHistoryDisabled"),
        _ => None,
    }
}

fn capability_remote_field(capability: &str) -> Option<&'static str> {
    match capability {
        "webcam" => Some("webcam"),
        "microphone" => Some("microphone"),
        "contacts" => Some("contacts"),
        "appointments" => Some("calendar"),
        "phoneCall" => Some("phoneCall"),
        "phoneCallHistory" => Some("callHistory"),
        "chat" => Some("messaging"),
        "userNotificationListener" => Some("notifications"),
        "documentsLibrary" => Some("documents"),
        "picturesLibrary" => Some("pictures"),
        "videosLibrary" => Some("videos"),
        "broadFileSystemAccess" => Some("fileSystem"),
        "gazeInput" => Some("gazeInput"),
        "appDiagnostics" => Some("appDiagnostics"),
        "userAccountInformation" => Some("userAccountInformation"),
        "bluetoothSync" => Some("bluetoothSync"),
        _ => None,
    }
}

fn insert_dot_path(root: &mut Value, path: &str, value: Value) {
    let mut cursor = root;
    let mut segments = path.split('.').peekable();
    while let Some(segment) = segments.next() {
        if segments.peek().is_none() {
            if let Value::Object(map) = cursor {
                map.insert(segment.to_string(), value.clone());
            }
            return;
        }
        let map = cursor
            .as_object_mut()
            .expect("remote state patch root is an object");
        cursor = map
            .entry(segment.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
    }
}

fn merge_remote_patch(base: &mut Value, patch: &Value) {
    match (base, patch) {
        (Value::Object(base_map), Value::Object(patch_map)) => {
            for (key, value) in patch_map {
                merge_remote_patch(base_map.entry(key.clone()).or_insert(Value::Null), value);
            }
        }
        (slot, value) => *slot = value.clone(),
    }
}

fn mirrored_remote_patch(path: &str, value: Value) -> Value {
    let mut patch = Value::Object(Map::new());
    insert_dot_path(&mut patch, &format!("ideal.{path}"), value.clone());
    insert_dot_path(&mut patch, &format!("current.{path}"), value);
    patch
}

fn remote_command_settings_patch(update: &RemoteCommandStateUpdate) -> Option<Value> {
    if let Some(rest) = update.catalog_id.strip_prefix("privacy.") {
        let (key, enabled) = rest
            .strip_suffix(".enable")
            .map(|key| (key, true))
            .or_else(|| rest.strip_suffix(".disable").map(|key| (key, false)))?;
        return Some(mirrored_remote_patch(
            privacy_remote_path(key)?,
            Value::Bool(enabled),
        ));
    }

    let (path, value) = match update.catalog_id.as_str() {
        // The Pro sidecar executes these monitor commands before handing their
        // result to Free. Mirror that effective state into settings so the
        // Privacy card does not display a stale local toggle.
        "monitoring.screen_capture.start" => {
            ("privacy.screenCapture.detectionEnabled", Value::Bool(true))
        }
        "monitoring.screen_capture.stop" => {
            ("privacy.screenCapture.detectionEnabled", Value::Bool(false))
        }
        // Only the on/off preference follows Fleet; the UI reconcile hooks
        // would otherwise revert the monitor to the stale preference.
        "monitoring.ransomware.start" => ("privacy.ransomwareMonitor.enabled", Value::Bool(true)),
        "monitoring.ransomware.stop" => ("privacy.ransomwareMonitor.enabled", Value::Bool(false)),
        "monitoring.auth_anomaly.start" => {
            ("privacy.authAnomalyMonitor.enabled", Value::Bool(true))
        }
        "monitoring.auth_anomaly.stop" => {
            ("privacy.authAnomalyMonitor.enabled", Value::Bool(false))
        }
        "monitoring.remote_access.start" => {
            ("privacy.remoteAccessMonitor.enabled", Value::Bool(true))
        }
        "monitoring.remote_access.stop" => {
            ("privacy.remoteAccessMonitor.enabled", Value::Bool(false))
        }
        "monitoring.wifi_guard.start" => ("network.wifiGuard.enabled", Value::Bool(true)),
        "monitoring.wifi_guard.stop" => ("network.wifiGuard.enabled", Value::Bool(false)),
        "monitoring.driver_watch.start" => ("security.drivers.watchEnabled", Value::Bool(true)),
        "monitoring.driver_watch.stop" => ("security.drivers.watchEnabled", Value::Bool(false)),
        "defender.enable" => ("tweaks.security.defenderDisabled", Value::Bool(false)),
        "usb.writeprotect.enable" => ("tweaks.security.usbWriteProtect", Value::Bool(true)),
        "usb.writeprotect.disable" => ("tweaks.security.usbWriteProtect", Value::Bool(false)),
        "usb.storage.lockdown.enable" => ("tweaks.security.usbStorageLockdown", Value::Bool(true)),
        "usb.storage.lockdown.disable" => {
            ("tweaks.security.usbStorageLockdown", Value::Bool(false))
        }
        "capability.set" => {
            let capability = update.payload.get("Capability")?.as_str()?;
            let access = update.payload.get("Access")?.as_str()?;
            if access != "Allow" && access != "Deny" {
                return None;
            }
            let field = capability_remote_field(capability)?;
            return Some(mirrored_remote_patch(
                &format!("privacy.appCapabilities.{field}"),
                Value::String(access.to_string()),
            ));
        }
        _ => return None,
    };
    Some(mirrored_remote_patch(path, value))
}

async fn apply_remote_command_updates(resp: &Value) -> Result<usize, ApplyError> {
    let updates: Vec<RemoteCommandStateUpdate> = serde_json::from_value(
        resp.get("commandUpdates")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
    )
    .map_err(|e| ApplyError::PolicyError(format!("invalid fleet command state: {e}")))?;

    let mut patch = Value::Object(Map::new());
    let mut command_ids = Vec::new();
    for update in &updates {
        if let Some(update_patch) = remote_command_settings_patch(update) {
            merge_remote_patch(&mut patch, &update_patch);
            command_ids.push(update.command_id.clone());
        }
    }
    if command_ids.is_empty() {
        return Ok(0);
    }

    // Persist first, ack second. A failed write leaves the Pro queue intact so
    // the next poll retries instead of silently losing verified admin intent.
    crate::settings::patch_settings(patch).map_err(ApplyError::PolicyError)?;
    let applied_count = command_ids.len();
    crate::sidecar::dispatch_paid_command(
        "fleet_agent_ack_remote_state",
        serde_json::json!({ "commandIds": &command_ids }),
    )
    .await
    .map_err(|e| {
        if is_transport_err(&e) {
            ApplyError::TransportFailure(e)
        } else {
            ApplyError::PolicyError(e)
        }
    })?;
    Ok(applied_count)
}

/// Internal (typed) implementation of fleet_apply_pending_epoch.
/// Returns `ApplyError::TransportFailure` when the Pro IPC channel is broken
/// (pipe dead, spawn failed, timeout) and `ApplyError::PolicyError` for all
/// other rejections (no pinned key, bad signature, epoch not newer, etc.).
/// KT: the apply loop uses this to distinguish genuine "Pro unreachable" from
/// reachable-but-policy-rejected so backoff/status are not mis-escalated.
pub async fn fleet_apply_pending_epoch_typed() -> Result<serde_json::Value, ApplyError> {
    // A Windows named mutex is thread-owned. Acquire, run the async policy
    // transaction, and release on the same blocking thread. This serializes
    // epoch commit with the Shield supervisor across Free processes.
    let runtime = tokio::runtime::Handle::current();
    // This pass is the only writer of the profile's adopted epoch, so it has
    // priority over the background Shield tick: the tick yields while this is
    // waiting for or holding the lock, and this waits long enough to outlast
    // a tick that already held it.
    let priority = EpochApplyPriority::claim();
    let result = tokio::task::spawn_blocking(move || {
        let _guard = crate::paths::acquire_machine_state_lock_for("fleet-shield-policy", 30_000)
            .map_err(ApplyError::PolicyError)?;
        runtime.block_on(fleet_apply_pending_epoch_inner())
    })
    .await
    .map_err(|error| ApplyError::PolicyError(format!("Shield policy worker failed: {error}")))?;
    drop(priority);
    // A newly adopted epoch is what the Shield tick has been waiting for:
    // end its back-off so the signed Shield state applies on the next tick.
    if result
        .as_ref()
        .is_ok_and(|applied| {
            // An adopted epoch (it returns the new settings), not merely a
            // remote-command update.
            applied.get("applied").and_then(Value::as_bool) == Some(true)
                && applied.get("settings").is_some()
        })
    {
        request_shield_retry();
    }
    result
}

/// What the protected service says about the enrollment generation of an
/// epoch, read from its session-helper `get_policy` (no secrets, and no
/// administrator privilege needed).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct GenerationEvidence {
    /// Generation of the machine trust record.
    trust_generation: Option<String>,
    /// A user-confirmed privileged provision or re-enrollment established
    /// exactly that generation (a persistent service field, not an audit scan).
    confirmed: bool,
    /// The newest policy the service holds for its current generation.
    service_policy_generation: Option<String>,
    service_policy_version: Option<i64>,
}

#[derive(Debug, PartialEq)]
enum EpochFloorDecision {
    /// Apply the epoch (recording its generation), possibly below the floor.
    Adopt(Option<crate::settings::EpochGeneration>),
    /// Keep the current epoch. `rollback` is an older epoch inside the same
    /// generation, as opposed to the adopted epoch simply being re-delivered.
    NotNewer { rollback: bool },
    /// The epoch is not adoptable; the closed-vocabulary code says which
    /// condition failed.
    Refused(&'static str),
}

/// Epoch numbers restart per enrollment generation.
///
/// * An epoch is adopted only if its signed generation IS the generation the
///   protected service currently trusts. Anything else (an old generation
///   replayed with a higher number, a mismatch after a later replace) is
///   refused outright, whatever its number.
/// * Once a generation is tracked, an epoch with no verified generation is
///   refused (the unsigned epoch alone does not bind a generation).
/// * Inside the recorded generation the floor is strictly monotonic.
/// * Below the floor, only the first epoch of a different, user-confirmed
///   generation is adopted, never below the policy the service already holds
///   for it. Adopting records the generation, which is what makes the reset
///   one-shot: the same generation can never reset the floor again.
fn epoch_floor_decision(
    applied: i64,
    recorded_generation: Option<&str>,
    version: i64,
    epoch_generation: Option<&str>,
    evidence: Option<&GenerationEvidence>,
) -> EpochFloorDecision {
    use crate::settings::EpochGeneration;
    let binding = |generation: &str, floor_reset| {
        Some(EpochGeneration { generation: generation.to_string(), floor_reset, epoch_hash: None })
    };
    let newer = version > applied;
    let Some(generation) = epoch_generation else {
        if !newer {
            return EpochFloorDecision::NotNewer { rollback: version < applied };
        }
        return if recorded_generation.is_some() {
            EpochFloorDecision::Refused("epoch_envelope_required")
        } else {
            EpochFloorDecision::Adopt(None) // legacy profile: no generation tracked yet
        };
    };
    if !newer && recorded_generation == Some(generation) {
        return EpochFloorDecision::NotNewer { rollback: version < applied };
    }
    // The very same number as the floor is, absent proof, most likely the
    // adopted epoch delivered again (a floor recorded before generations were
    // tracked): hold quietly instead of flagging an error.
    let refuse = |code: &'static str| {
        if version == applied {
            EpochFloorDecision::NotNewer { rollback: false }
        } else {
            EpochFloorDecision::Refused(code)
        }
    };
    let trusted = evidence.filter(|evidence| evidence.trust_generation.is_some());
    let Some(evidence) = trusted else {
        // An untracked legacy profile keeps its old behaviour when the
        // service cannot be asked; a tracked one fails closed.
        if newer && recorded_generation.is_none() {
            return EpochFloorDecision::Adopt(None);
        }
        return refuse("epoch_service_evidence_unavailable");
    };
    if evidence.trust_generation.as_deref() != Some(generation) {
        return refuse("epoch_trust_generation_differs");
    }
    if newer {
        return EpochFloorDecision::Adopt(binding(generation, false));
    }
    if version < 1 {
        return refuse("epoch_version_invalid");
    }
    if !evidence.confirmed {
        return refuse("epoch_trust_unconfirmed");
    }
    if evidence.service_policy_generation.as_deref() == Some(generation)
        && evidence.service_policy_version.is_some_and(|held| held > version)
    {
        return refuse("epoch_below_service_floor");
    }
    EpochFloorDecision::Adopt(binding(generation, true))
}

/// The enrollment generation of the signed envelope that carries `epoch`,
/// verified against the pinned key and this device; `None` when the response
/// has no such envelope (the epoch then follows the plain monotonic rule).
fn verified_epoch_generation(
    settings: &crate::settings::AppSettings,
    response: &Value,
    epoch: &Value,
) -> Option<String> {
    let envelope: wincmd_shared::fleet::PolicyEnvelope =
        serde_json::from_value(response.get("policyEnvelope").cloned()?).ok()?;
    // `validate_cached_shield_envelope` returns the pinned SIGNER key it
    // verified against, not the generation: take the generation from the
    // envelope itself, which that validation has just proven canonical.
    validate_cached_shield_envelope(settings, &envelope).ok()?;
    if serde_json::to_value(envelope.config.as_ref()).ok().as_ref() != Some(epoch) {
        return None;
    }
    envelope.enrollment_generation.clone()
}

/// Ask the protected service which generation it trusts, whether that was
/// user-confirmed, and what policy it holds. `None` (fail closed) when the
/// service cannot answer or predates these fields.
async fn generation_evidence() -> Option<GenerationEvidence> {
    let policy = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        crate::svc_client::call("svc.fleet.get_policy", serde_json::json!({})),
    )
    .await
    .ok()?
    .ok()?;
    Some(generation_evidence_from(&policy))
}

fn generation_evidence_from(policy: &Value) -> GenerationEvidence {
    GenerationEvidence {
        trust_generation: policy
            .get("trust_generation")
            .and_then(Value::as_str)
            .map(str::to_owned),
        confirmed: policy
            .get("trust_generation_confirmed")
            .and_then(Value::as_bool)
            == Some(true),
        service_policy_generation: policy
            .pointer("/policy/enrollment_generation")
            .and_then(Value::as_str)
            .map(str::to_owned),
        service_policy_version: policy.pointer("/policy/config/version").and_then(Value::as_i64),
    }
}

static EPOCH_ADOPTION_ISSUE: RwLock<Option<&'static str>> = RwLock::new(None);

fn set_epoch_adoption_issue(code: Option<&'static str>) {
    let previous = EPOCH_ADOPTION_ISSUE.write().ok().map(|mut slot| std::mem::replace(&mut *slot, code));
    if let (Some(code), Some(previous)) = (code, previous) {
        if previous != Some(code) {
            crate::log_message_src(
                "warn",
                "core",
                &format!("[FleetEpoch] adoption refused: {code}"),
            );
        }
    }
}

/// Closed vocabulary shown by the Fleet panel (never free text).
pub(crate) fn epoch_adoption_issue() -> Option<&'static str> {
    EPOCH_ADOPTION_ISSUE.read().ok().and_then(|slot| *slot)
}

/// Fleet is off or unlicensed: a stale refusal must not outlive the link.
pub(crate) fn clear_epoch_adoption_issue() {
    set_epoch_adoption_issue(None);
}

/// The settings the Shield transaction is prepared from. After a confirmed
/// generation change (`floor_reset`) a transaction belonging to any other
/// signed epoch is void and is left out; one for this signed epoch stays.
fn shield_transaction_basis(
    settings: &crate::settings::AppSettings,
    floor_reset: bool,
    epoch_signature_hash: &str,
) -> crate::settings::AppSettings {
    let mut basis = settings.clone();
    if floor_reset
        && basis
            .app
            .fleet
            .privacy_shield_policy_transaction
            .as_ref()
            .is_some_and(|transaction| transaction.epoch_signature_hash != epoch_signature_hash)
    {
        basis.app.fleet.privacy_shield_policy_transaction = None;
    }
    basis
}

/// The "keep the current epoch" outcome: still deliver verified command
/// updates and refresh the service's cached policy, but adopt nothing.
async fn epoch_floor_hold(
    operation_id: &str,
    response: &Value,
    version: i64,
    reason: &str,
) -> Result<serde_json::Value, ApplyError> {
    let remote_updates_applied = apply_remote_command_updates(response).await?;
    refresh_cached_service_shield_policy(response)
        .await
        .map_err(ApplyError::PolicyError)?;
    record_fleet_lifecycle(
        operation_id,
        DiagnosticLifecycle::Verified,
        DiagnosticOutcome::Succeeded,
        "verified",
        None,
    );
    Ok(serde_json::json!({
        "applied": remote_updates_applied > 0,
        "remoteUpdatesApplied": remote_updates_applied,
        "reason": reason,
        "version": version,
    }))
}

async fn fleet_apply_pending_epoch_inner() -> Result<serde_json::Value, ApplyError> {
    let operation_id = format!("FLEET-{}", chrono::Utc::now().timestamp_millis());
    record_fleet_lifecycle(
        &operation_id,
        DiagnosticLifecycle::Requested,
        DiagnosticOutcome::Started,
        "requested",
        None,
    );
    crate::license::require_service_feature("fleet").map_err(ApplyError::PolicyError)?;

    // The dispatch call is the ONLY place a transport failure can originate.
    let mut resp =
        crate::sidecar::dispatch_paid_command("fleet_agent_pending_epoch", serde_json::Value::Null)
            .await
            .map_err(|e| {
                record_fleet_lifecycle(
                    &operation_id,
                    DiagnosticLifecycle::Delivered,
                    DiagnosticOutcome::Failed,
                    "delivery",
                    Some("FLT.DELIVERY.FAILED"),
                );
                // KT: classify by error string; see is_transport_err for the heuristics.
                if is_transport_err(&e) {
                    ApplyError::TransportFailure(e)
                } else {
                    // Semantic Pro error ([pro:...]) — pipe still alive, not a transport failure.
                    ApplyError::PolicyError(e)
                }
            })?;
    // Recovery policy application remains gated until the service can bind a
    // verified Windows readback to its current generation.
    if RECOVERY_POLICY_APPLY_READY && resp.get("epoch").is_none_or(Value::is_null) {
        let trust = crate::svc_client::call("svc.fleet.get_trust", serde_json::json!({})).await.map_err(ApplyError::PolicyError)?;
        let policy = crate::svc_client::call("svc.fleet.get_policy", serde_json::json!({})).await.map_err(ApplyError::PolicyError)?;
        let settings = crate::settings::read_settings_for_recovery_readback().map_err(ApplyError::PolicyError)?;
        if let Some(candidate) = recovery_policy_candidate(&settings, &trust, &policy).map_err(ApplyError::PolicyError)? { resp = candidate; }
    }
    record_fleet_lifecycle(
        &operation_id,
        DiagnosticLifecycle::Delivered,
        DiagnosticOutcome::Progress,
        "delivered",
        None,
    );
    // The sidecar has returned an authenticated Fleet response. This is a
    // receipt only; it is deliberately separate from Windows application and
    // later verification below.
    record_fleet_lifecycle(
        &operation_id,
        DiagnosticLifecycle::Acknowledged,
        DiagnosticOutcome::Progress,
        "acknowledged",
        None,
    );

    let epoch = resp
        .get("epoch")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    if epoch.is_null() {
        // Nothing pending, so nothing is being refused.
        set_epoch_adoption_issue(None);
        let remote_updates_applied = apply_remote_command_updates(&resp).await?;
        refresh_cached_service_shield_policy(&resp)
            .await
            .map_err(ApplyError::PolicyError)?;
        record_fleet_lifecycle(
            &operation_id,
            DiagnosticLifecycle::Verified,
            DiagnosticOutcome::Succeeded,
            "verified",
            None,
        );
        return Ok(serde_json::json!({
            "applied": remote_updates_applied > 0,
            "remoteUpdatesApplied": remote_updates_applied,
            "reason": "no_pending_epoch",
        }));
    }

    let version = epoch.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
    let settings = crate::settings::read_settings().map_err(ApplyError::PolicyError)?;
    let applied = settings.policy.master_config_version.unwrap_or(0) as i64;
    // Epoch numbers restart for each enrollment generation, so the floor is
    // per generation. The generation comes from the signed envelope that
    // carries this exact epoch, never from the unsigned epoch itself.
    let epoch_generation = verified_epoch_generation(&settings, &resp, &epoch);
    // The service's word on the generation is needed whenever an epoch would
    // be adopted or could reset the floor; the steady state (the recorded
    // generation's own epoch redelivered) needs no service call.
    let evidence = if epoch_generation.as_deref().is_some_and(|generation| {
        version > applied || settings.policy.master_config_generation.as_deref() != Some(generation)
    }) {
        generation_evidence().await
    } else {
        None
    };
    let floor = epoch_floor_decision(
        applied,
        settings.policy.master_config_generation.as_deref(),
        version,
        epoch_generation.as_deref(),
        evidence.as_ref(),
    );
    let generation_binding = match floor {
        EpochFloorDecision::Adopt(binding) => {
            set_epoch_adoption_issue(None);
            binding
        }
        EpochFloorDecision::NotNewer { rollback } => {
            // Steady state (the adopted epoch is the pending one) is silent;
            // an older epoch within the same generation is a rollback.
            set_epoch_adoption_issue(rollback.then_some("epoch_rollback_refused"));
            return epoch_floor_hold(&operation_id, &resp, version, "not_newer").await;
        }
        EpochFloorDecision::Refused(code) => {
            if epoch_adoption_issue() != Some(code) {
                // Generation ids are not secrets; the first eight characters
                // are enough to tell which side disagrees.
                let short = |value: Option<&str>| value.map_or("none".to_string(), |v| v.chars().take(8).collect());
                crate::log_message_src(
                    "warn",
                    "core",
                    &format!(
                        "[FleetEpoch] refusal detail: epoch={version} floor={applied} epoch_generation={} recorded_generation={} service_trust_generation={} service_confirmed={} service_policy={}@{}",
                        short(epoch_generation.as_deref()),
                        short(settings.policy.master_config_generation.as_deref()),
                        short(evidence.as_ref().and_then(|e| e.trust_generation.as_deref())),
                        evidence.as_ref().is_some_and(|e| e.confirmed),
                        short(evidence.as_ref().and_then(|e| e.service_policy_generation.as_deref())),
                        evidence.as_ref().and_then(|e| e.service_policy_version).map_or("none".to_string(), |v| v.to_string()),
                    ),
                );
            }
            set_epoch_adoption_issue(Some(code));
            return epoch_floor_hold(&operation_id, &resp, version, code).await;
        }
    };
    // The binding names the signed epoch so a floor reset voids only the
    // previous generation's Shield transaction, atomically with the commit.
    let generation_binding = generation_binding.map(|mut binding| {
        use sha2::Digest;
        binding.epoch_hash = epoch
            .get("signature")
            .and_then(Value::as_str)
            .map(|signed| hex::encode(sha2::Sha256::digest(signed.as_bytes())));
        binding
    });

    // Never apply unsigned/unpinned fleet policy.
    // KT: no pinned key is a reachable config state (device enrolled without key);
    // this is a PolicyError, NOT a transport failure.
    if settings.policy.fleet_signing_key.is_none() {
        record_fleet_lifecycle(
            &operation_id,
            DiagnosticLifecycle::Acknowledged,
            DiagnosticOutcome::Failed,
            "authorization",
            Some("FLT.SIGNING_KEY.MISSING"),
        );
        return Err(ApplyError::PolicyError(
            "cannot apply fleet policy: no pinned fleet signing key".to_string(),
        ));
    }

    let config = epoch
        .get("config_json")
        .cloned()
        .unwrap_or(serde_json::json!({}));
    let locked_paths: Vec<String> = epoch
        .get("locked_paths")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let managed = epoch
        .get("managed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let target_kind = epoch
        .get("target_kind")
        .and_then(|v| v.as_str())
        .map(String::from);
    let target_id = epoch
        .get("target_id")
        .and_then(|v| v.as_str())
        .map(String::from);
    let signature = epoch
        .get("signature")
        .and_then(|v| v.as_str())
        .map(String::from);
    let signer_key = epoch
        .get("signer_key")
        .and_then(|v| v.as_str())
        .map(String::from);

    let config_version = u32::try_from(version).map_err(|_| {
        ApplyError::PolicyError("Fleet policy version is outside the supported range".into())
    })?;
    // Verify the exact signed candidate before any native pause. The commit
    // below independently repeats this validation under the settings lock.
    let preview = match &generation_binding {
        Some(binding) => crate::settings::preview_verified_admin_config_in_generation(
            config.clone(),
            locked_paths.clone(),
            "merge".to_string(),
            config_version,
            signature.clone(),
            signer_key.clone(),
            target_kind.clone(),
            target_id.clone(),
            Some(managed),
            binding,
        ),
        None => crate::settings::preview_verified_admin_config(
            config.clone(),
            locked_paths.clone(),
            "merge".to_string(),
            config_version,
            signature.clone(),
            signer_key.clone(),
            target_kind.clone(),
            target_id.clone(),
            Some(managed),
        ),
    }
    .map_err(ApplyError::PolicyError)?;
    let epoch_signature_hash = {
        use sha2::Digest;
        let signed = signature.as_deref().ok_or_else(|| {
            ApplyError::PolicyError("Shield policy epoch has no signature".into())
        })?;
        hex::encode(sha2::Sha256::digest(signed.as_bytes()))
    };
    let shield_changed = serde_json::to_value(&preview.ideal.privacy.privacy_shield).ok()
        != serde_json::to_value(&settings.ideal.privacy.privacy_shield).ok();
    let shield_policy_envelope = if shield_changed
        || settings
            .app
            .fleet
            .privacy_shield_policy_transaction
            .is_some()
    {
        let envelope: wincmd_shared::fleet::PolicyEnvelope =
            serde_json::from_value(resp.get("policyEnvelope").cloned().unwrap_or(Value::Null))
                .map_err(|_| {
                    ApplyError::PolicyError("signed Shield policy envelope is unavailable".into())
                })?;
        let pinned = settings
            .policy
            .fleet_signing_key
            .as_deref()
            .ok_or_else(|| ApplyError::PolicyError("Fleet signing key is unavailable".into()))?;
        if envelope.signer_key != pinned
            || envelope.device_id.0 != settings.device_id
            || !wincmd_shared::fleet::verify_signature_b64(
                pinned,
                &envelope.preimage(),
                &envelope.signature,
            )
            || serde_json::to_value(envelope.config.as_ref()).ok() != Some(epoch.clone())
            || envelope
                .enrollment_generation
                .as_ref()
                .is_none_or(|generation| {
                    uuid::Uuid::parse_str(generation)
                        .ok()
                        .is_none_or(|id| id.to_string() != *generation)
                })
            || envelope
                .config_revision
                .is_none_or(|revision| revision < i64::from(config_version))
            || envelope
                .resolution_revision
                .is_none_or(|revision| revision < 0)
        {
            return Err(ApplyError::PolicyError(
                "signed Shield policy envelope failed device binding".into(),
            ));
        }
        install_service_shield_policy(&envelope, pinned)
            .await
            .map_err(ApplyError::PolicyError)?;
        Some(envelope)
    } else {
        None
    };
    // On a confirmed generation change the previous generation's unfinished
    // Shield transaction counted epochs in a numbering that no longer applies;
    // it must not block the new generation's first epoch. A transaction for
    // this very signed epoch is kept: it carries crash-recovery data (was it
    // running, pre-pause options, owner session, a requested local stop).
    // The settings commit clears the void one atomically (see epoch_write).
    let transaction_basis = shield_transaction_basis(
        &settings,
        generation_binding.as_ref().is_some_and(|binding| binding.floor_reset),
        &epoch_signature_hash,
    );
    let mut shield_transaction = if shield_changed
        || settings
            .app
            .fleet
            .privacy_shield_policy_transaction
            .as_ref()
            .is_some_and(|tx| tx.epoch_version == config_version)
    {
        Some(
            prepare_shield_policy_transaction(
                &transaction_basis,
                &preview,
                config_version,
                &epoch_signature_hash,
                shield_policy_envelope.as_ref().ok_or_else(|| {
                    ApplyError::PolicyError("signed Shield policy envelope is unavailable".into())
                })?,
                shield_policy_envelope
                    .as_ref()
                    .and_then(|envelope| envelope.resolution_revision)
                    .ok_or_else(|| {
                        ApplyError::PolicyError(
                            "signed Shield resolution revision is unavailable".into(),
                        )
                    })?,
            )
            .await
            .map_err(ApplyError::PolicyError)?,
        )
    } else {
        None
    };

    // apply_verified_admin_config can fail on signature verification — also a PolicyError.
    record_fleet_lifecycle(
        &operation_id,
        DiagnosticLifecycle::Applying,
        DiagnosticOutcome::Progress,
        "applying",
        None,
    );
    let updated_result = match &generation_binding {
        Some(binding) => crate::settings::apply_verified_admin_config_in_generation(
            config,
            locked_paths,
            "merge".to_string(),
            config_version,
            signature,
            signer_key,
            target_kind,
            target_id,
            Some(managed),
            binding,
        ),
        None => crate::settings::apply_verified_admin_config(
            config,
            locked_paths,
            "merge".to_string(),
            config_version,
            signature,
            signer_key,
            target_kind,
            target_id,
            Some(managed),
        ),
    };
    let updated = match updated_result {
        Ok(updated) => updated,
        Err(error) => {
            record_fleet_lifecycle(
                &operation_id,
                DiagnosticLifecycle::Applying,
                DiagnosticOutcome::Failed,
                "applying",
                Some("FLT.POLICY.APPLY_FAILED"),
            );
            if let Some(transaction) = &mut shield_transaction {
                advance_shield_policy_progress(
                    transaction,
                    ShieldPolicyProgressStage::Failed,
                    Some(ShieldPolicyProgressReason::PolicyApplyFailed),
                )
                .await
                .map_err(ApplyError::PolicyError)?;
            }
            return Err(ApplyError::PolicyError(error));
        }
    };
    if let Some(transaction) = &mut shield_transaction {
        advance_shield_policy_progress(
            transaction,
            ShieldPolicyProgressStage::SettingsApplied,
            None,
        )
        .await
        .map_err(ApplyError::PolicyError)?;
    }
    record_fleet_lifecycle(
        &operation_id,
        DiagnosticLifecycle::Applied,
        DiagnosticOutcome::Succeeded,
        "applied",
        None,
    );

    // A cached epoch may predate a command that executed moments ago. Apply
    // the verified command handoff last so it is the deterministic last writer
    // and cannot be immediately overwritten by older policy intent.
    let remote_updates_applied = apply_remote_command_updates(&resp).await?;
    record_fleet_lifecycle(
        &operation_id,
        DiagnosticLifecycle::Verified,
        DiagnosticOutcome::Succeeded,
        "verified",
        None,
    );

    Ok(serde_json::json!({
        "applied": true,
        "version": version,
        "remoteUpdatesApplied": remote_updates_applied,
        "settings": updated,
    }))
}

const RECOVERY_POLICY_APPLY_READY: bool = false;

/// Prepare a service-owned recovery envelope for the existing verified epoch
/// pipeline. Equal versions need generation-specific readback, not a settings
/// version inherited from the previous identity.
fn recovery_policy_candidate(settings: &crate::settings::AppSettings, trust: &Value, response: &Value) -> Result<Option<Value>, String> {
    if trust.get("service_enabled").and_then(Value::as_bool) != Some(true)
        || response.get("trust_bound").and_then(Value::as_bool) != Some(true) { return Err("Fleet service trust is unavailable".into()); }
    let Some(policy) = response.get("policy").filter(|v| !v.is_null()) else { return Ok(None) };
    let envelope: wincmd_shared::fleet::PolicyEnvelope = serde_json::from_value(policy.clone()).map_err(|_| "signed recovery policy is malformed")?;
    validate_cached_shield_envelope(settings, &envelope)?;
    let bound = trust.get("trust").ok_or("Fleet service trust is unavailable")?;
    if bound.get("org_id").and_then(Value::as_str) != Some(envelope.org_id.0.as_str())
        || bound.get("device_id").and_then(Value::as_str) != Some(envelope.device_id.0.as_str())
        || bound.get("signer_key").and_then(Value::as_str) != Some(envelope.signer_key.as_str())
        || bound.get("enrollment_generation").and_then(Value::as_str) != envelope.enrollment_generation.as_deref() {
        return Err("Fleet recovery policy does not match current service trust".into());
    }
    let Some(epoch) = envelope.config.as_ref() else { return Ok(None) };
    if epoch.version == i64::from(settings.policy.master_config_version.unwrap_or(0)) {
        if !crate::settings::recovery_signed_settings_readback(settings,epoch)? {
            return Err("Fleet recovery desired settings differ from the signed policy".into());
        }
        // A settings match is not proof that Windows or native monitors applied it.
        return Err("Fleet recovery policy requires generation-specific application verification".into());
    }
    if epoch.version < i64::from(settings.policy.master_config_version.unwrap_or(0)) {
        return Err("Fleet recovery policy requires generation-specific application verification".into());
    }
    Ok(Some(serde_json::json!({"epoch":epoch,"policyEnvelope":envelope})))
}

async fn install_service_shield_policy(
    envelope: &wincmd_shared::fleet::PolicyEnvelope,
    pinned: &str,
) -> Result<(), String> {
    let args = serde_json::json!({"policy": envelope});
    match crate::svc_client::call("svc.fleet.install_policy", args.clone()).await {
        Ok(_) => {
            crate::paste_monitor::set_content_reporting_identity(envelope);
            return Ok(());
        }
        Err(error) if service_policy_not_provisioned(&error) => {}
        Err(error) => return Err(error),
    }
    // A first enrollment may have a verified Pro proof but no provisioned
    // service trust yet. The SYSTEM service independently validates the
    // service-issued one-use challenge, signature and captured admin token.
    let proof =
        crate::sidecar::dispatch_paid_command("fleet_agent_enrollment_trust", Value::Null).await?;
    let trust = proof
        .get("trust")
        .ok_or("Fleet enrollment trust is unavailable")?;
    let generation = envelope
        .enrollment_generation
        .as_deref()
        .ok_or("signed Shield enrollment generation is unavailable")?;
    if trust.get("device_id").and_then(Value::as_str) != Some(envelope.device_id.0.as_str())
        || trust.get("org_id").and_then(Value::as_str) != Some(envelope.org_id.0.as_str())
        || trust.get("signer_key").and_then(Value::as_str) != Some(pinned)
        || trust.get("enrollment_generation").and_then(Value::as_str) != Some(generation)
        || proof.get("signature").and_then(Value::as_str).is_none()
    {
        return Err("Fleet enrollment proof does not match the signed device policy".into());
    }
    crate::svc_client::call("svc.fleet.provision_trust", proof).await?;
    crate::svc_client::call("svc.fleet.install_policy", args).await?;
    crate::paste_monitor::set_content_reporting_identity(envelope);
    Ok(())
}

fn service_policy_not_provisioned(error: &str) -> bool {
    error
        .strip_prefix(
            "service rejected request: fleet_policy_rejected (not_provisioned) [operation ",
        )
        .and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
}

/// A Shield revision can advance without a new configuration epoch. Pro
/// supplies the complete signed envelope even when no new epoch is applied.
async fn refresh_cached_service_shield_policy(resp: &Value) -> Result<(), String> {
    refresh_cached_service_shield_policy_with(
        resp,
        crate::settings::read_settings,
        |envelope, pinned| async move {
            install_service_shield_policy(&envelope, &pinned).await?;
            if let Some(epoch) = envelope.config.as_ref() {
                crate::settings::relay_committed_content_epoch(epoch)?;
            }
            note_installed_service_policy(&envelope);
            Ok(())
        },
    )
    .await
}

static INSTALLED_POLICY_KEY: Mutex<Option<String>> = Mutex::new(None);

/// A policy the service did not hold before (the first one, or a new
/// generation/revision) is what a back-off on "service Shield policy is
/// unavailable" is waiting for: let the Shield tick retry at once.
fn note_installed_service_policy(envelope: &wincmd_shared::fleet::PolicyEnvelope) {
    let key = format!(
        "{:?}/{:?}/{:?}/{}",
        envelope.enrollment_generation,
        envelope.config_revision,
        envelope.resolution_revision,
        envelope.shield_revision
    );
    let mut last = INSTALLED_POLICY_KEY.lock().unwrap_or_else(|p| p.into_inner());
    if last.as_deref() != Some(key.as_str()) {
        *last = Some(key);
        request_shield_retry();
    }
}

async fn refresh_cached_service_shield_policy_with<F, Fut>(
    resp: &Value,
    read_settings: impl FnOnce() -> Result<crate::settings::AppSettings, String>,
    install: F,
) -> Result<(), String>
where
    F: FnOnce(wincmd_shared::fleet::PolicyEnvelope, String) -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    let Some(value) = resp.get("policyEnvelope").filter(|value| !value.is_null()) else {
        return Ok(());
    };
    let envelope: wincmd_shared::fleet::PolicyEnvelope = serde_json::from_value(value.clone())
        .map_err(|_| "signed Shield policy envelope is malformed".to_string())?;
    let settings = read_settings()?;
    let pinned = validate_cached_shield_envelope(&settings, &envelope)?;
    install(envelope, pinned).await
}

fn validate_cached_shield_envelope(
    settings: &crate::settings::AppSettings,
    envelope: &wincmd_shared::fleet::PolicyEnvelope,
) -> Result<String, String> {
    let pinned = settings
        .policy
        .fleet_signing_key
        .as_deref()
        .filter(|key| !key.is_empty())
        .ok_or("Fleet signing key is unavailable")?;
    let generation = envelope
        .enrollment_generation
        .as_deref()
        .and_then(|value| {
            uuid::Uuid::parse_str(value)
                .ok()
                .filter(|id| id.to_string() == value)
        })
        .ok_or("signed Shield enrollment generation is unavailable")?;
    if generation.is_nil()
        || envelope.signer_key != pinned
        || envelope.device_id.0 != settings.device_id
        || envelope.shield_revision < 0
        || envelope.config_revision.is_none_or(|revision| revision < 0)
        || envelope
            .resolution_revision
            .is_none_or(|revision| revision < 0)
        || envelope.config.as_ref().is_some_and(|config| {
            envelope
                .config_revision
                .is_none_or(|revision| revision < config.version)
        })
        || envelope
            .shield
            .as_ref()
            .is_some_and(|shield| shield.revision < 0 || shield.revision > envelope.shield_revision)
        || !wincmd_shared::fleet::verify_signature_b64(
            pinned,
            &envelope.preimage(),
            &envelope.signature,
        )
    {
        return Err("signed Shield policy envelope failed device binding".into());
    }
    Ok(pinned.to_string())
}

/// Each Windows profile has its own Shield preferences, while the Fleet epoch
/// is machine-scoped. Refuse native Start when this profile has not adopted
/// the service's current signed projection; another user's epoch write must
/// not make stale local options look current.
pub(crate) async fn verify_service_shield_profile(
) -> Result<Option<(u32, bool, bool, bool)>, String> {
    let settings = crate::settings::read_settings()?;
    let response = service_shield_policy().await?;
    verified_shield_start_policy(&settings, &response)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalShieldStartProfile {
    Unbound,
    FleetBound(Option<(u32, bool, bool, bool)>),
}

pub(crate) async fn verify_local_shield_start_profile(
    settings: &crate::settings::AppSettings,
) -> Result<LocalShieldStartProfile, String> {
    local_shield_start_profile(settings, &service_shield_policy().await?)
}

fn local_shield_start_profile(
    settings: &crate::settings::AppSettings,
    response: &Value,
) -> Result<LocalShieldStartProfile, String> {
    if response.get("trust_bound").and_then(Value::as_bool) == Some(false) {
        if service_confirms_local_shield_unbound(response) {
            return Ok(LocalShieldStartProfile::Unbound);
        }
        return Err("The WinCommander service returned inconsistent Fleet policy status. Repair the service, then try Shield again.".into());
    }
    verified_shield_start_policy(settings, response).map(LocalShieldStartProfile::FleetBound)
}

fn service_confirms_local_shield_unbound(response: &Value) -> bool {
    // Older authenticated services could omit the generation fields, but supplied policy.
    response.get("trust_bound").and_then(Value::as_bool) == Some(false)
        && response.get("policy") == Some(&Value::Null)
        && response.get("trust_generation").is_none_or(Value::is_null)
        && response
            .get("trust_generation_confirmed")
            .is_none_or(|value| value.as_bool() == Some(false))
}

fn verified_shield_start_policy(
    settings: &crate::settings::AppSettings,
    response: &Value,
) -> Result<Option<(u32, bool, bool, bool)>, String> {
    verify_shield_profile_against_service(settings, response)?;
    // This is derived from the verified service envelope, not stale local
    // flags or a renderer-provided assertion.
    let Some(shield) = response.pointer("/policy/config/config_json/privacy/privacyShield") else {
        return Ok(None);
    };
    let delay = match shield.get("lookAwayDelaySeconds") {
        None => 10,
        Some(value) => value
            .as_u64()
            .filter(|value| *value <= 300)
            .ok_or("signed look-away delay is invalid")? as u32,
    };
    let enabled = signed_shield_look_away_detection(shield)?;
    let capture_phone = signed_shield_capture_flag(shield, "fleetCaptureOnPhone")?;
    let capture_faces = signed_shield_capture_flag(shield, "fleetCaptureOnMultiFace")?;
    Ok(Some((delay, enabled, capture_phone, capture_faces)))
}

fn signed_shield_capture_flag(shield: &Value, key: &str) -> Result<bool, String> {
    match shield.get(key) {
        None => Ok(false),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| "signed Shield capture setting is invalid".into()),
    }
}

#[cfg(test)]
#[test]
fn signed_capture_is_disabled_when_absent_and_rejects_malformed_values() {
    assert_eq!(
        signed_shield_capture_flag(&serde_json::json!({}), "fleetCaptureOnPhone"),
        Ok(false)
    );
    assert_eq!(
        signed_shield_capture_flag(
            &serde_json::json!({"fleetCaptureOnPhone": true}),
            "fleetCaptureOnPhone"
        ),
        Ok(true)
    );
    assert!(signed_shield_capture_flag(
        &serde_json::json!({"fleetCaptureOnPhone": "true"}),
        "fleetCaptureOnPhone"
    )
    .is_err());
}

fn signed_shield_look_away_detection(shield: &Value) -> Result<bool, String> {
    match shield.get("lookAwayDetectionEnabled") {
        None => Ok(true),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| "signed look-away detector setting is invalid".into()),
    }
}

pub(crate) fn effective_shield_look_away_delay(
    settings: &crate::settings::AppSettings,
    fleet_delay: Option<u32>,
) -> Result<u32, String> {
    let value = fleet_delay.unwrap_or_else(|| {
        settings
            .app
            .local_privacy_shield_look_away_delay_seconds
            .unwrap_or(0)
    });
    if value > 300 {
        return Err("Look-away delay must be between 0 and 300 seconds".into());
    }
    Ok(value)
}

tokio::task_local! {
    /// Reason token of the latest `svc.fleet.get_policy` answer made inside
    /// one supervisor apply ("n/a" when accepted). Scoped to that future, so
    /// a concurrent call elsewhere cannot overwrite it. Read only to decide
    /// what to REPORT for a blocked request.
    static SHIELD_SERVICE_REJECTION: std::cell::Cell<&'static str>;
}

/// Run `apply` and return its result with the rejection reason of its own
/// last `svc.fleet.get_policy` call.
async fn with_shield_service_rejection<F>(apply: F) -> (Result<(), String>, &'static str)
where
    F: std::future::Future<Output = Result<(), String>>,
{
    SHIELD_SERVICE_REJECTION
        .scope(std::cell::Cell::new("n/a"), async move {
            let result = apply.await;
            (result, SHIELD_SERVICE_REJECTION.with(std::cell::Cell::get))
        })
        .await
}

async fn service_shield_policy() -> Result<Value, String> {
    let result = crate::svc_client::call("svc.fleet.get_policy", serde_json::json!({})).await;
    let reason = result.as_ref().err().map_or("n/a", |error| shield_service_rejection_reason(error));
    // Outside a scoped supervisor apply there is nothing to record.
    let _ = SHIELD_SERVICE_REJECTION.try_with(|last| last.set(reason));
    result
        .map_err(|error| {
            crate::log_message_src(
                "warn",
                "core",
                &format!(
                    "[FleetPrivacyShield] service policy failure stage: {} reason: {}",
                    shield_service_error_stage(&error),
                    shield_service_rejection_reason(&error)
                ),
            );
            shield_service_error(&error).to_string()
        })
}

fn shield_service_error_stage(error: &str) -> &'static str {
    if error.starts_with("service connect failed:") {
        "connect"
    } else if error.starts_with("service Hello write") {
        "hello_write"
    } else if error.starts_with("service Hello acknowledgement") {
        "hello_ack"
    } else if error.starts_with("service request write") {
        "request_write"
    } else if error.starts_with("service reply timed out") {
        "reply_timeout"
    } else if error.starts_with("service reply read failed") {
        "reply_read"
    } else if error.starts_with("Service identity could not be verified") {
        "service_identity"
    } else if error.starts_with("service rejected request:") {
        "service_rejection"
    } else {
        "other"
    }
}

/// Fixed, path-free reason codes for a service "forbidden" rejection. The
/// service's peer-authorization messages are fixed strings, so mapping them to
/// tokens exposes no private detail while telling an operator which gate
/// rejected this app (path allow-list vs session vs rate limit).
fn shield_service_rejection_reason(error: &str) -> &'static str {
    if !error.starts_with("service rejected request: forbidden ") {
        return "n/a";
    }
    if error.contains("binary path is not on the allow-list") {
        "peer_path_not_allowed"
    } else if error.contains("not in the active interactive session") {
        "peer_wrong_session"
    } else if error.contains("peer identity could not be determined") {
        "peer_identity_unavailable"
    } else if error.contains("rate limit") {
        "peer_rate_limited"
    } else if error.contains("privileged verb requires") {
        "elevation_required"
    } else {
        "other"
    }
}

async fn service_shield_profile_is_bound() -> Result<bool, String> {
    let settings = crate::settings::read_settings()?;
    let response = service_shield_policy().await?;
    shield_supervisor_requires_policy_lock(&settings, &response)
}

fn shield_supervisor_requires_policy_lock(
    settings: &crate::settings::AppSettings,
    response: &Value,
) -> Result<bool, String> {
    let bound = response
        .get("trust_bound")
        .and_then(Value::as_bool)
        .ok_or("service Fleet trust state is unavailable")?;
    if !bound {
        verify_shield_profile_against_service(settings, response)?;
    }
    Ok(bound)
}

fn shield_service_error(error: &str) -> &'static str {
    if error.starts_with("service rejected request: forbidden ") {
        "WinCommander service rejected this app's identity. Restore the matching installed service, then try Shield again."
    } else if error.starts_with("service rejected request: unknown_verb ") {
        "WinCommander service is an older or incompatible version. Repair the installed service, then try Shield again."
    } else if error.starts_with("service rejected request: fleet_policy_unavailable ") {
        "WinCommander service cannot read the machine's Fleet policy. Repair the service policy before starting Shield."
    } else if error.starts_with("service connect failed:") || error.contains("timed out") {
        "WinCommander service could not be reached. Start or repair the service, then try Shield again."
    } else {
        "WinCommander could not verify the machine's Fleet policy. Check the service and try Shield again."
    }
}

#[cfg(test)]
mod shield_service_error_tests {
    use super::{
        shield_service_error, shield_service_error_stage, shield_supervisor_requires_policy_lock,
    };

    #[test]
    fn policy_diagnostics_report_only_fixed_stages() {
        assert_eq!(
            shield_service_error_stage("service connect failed: private detail"),
            "connect"
        );
        assert_eq!(
            shield_service_error_stage("service Hello acknowledgement timed out"),
            "hello_ack"
        );
        assert_eq!(
            shield_service_error_stage("service reply timed out"),
            "reply_timeout"
        );
        assert_eq!(
            shield_service_error_stage("unexpected private detail"),
            "other"
        );
    }

    #[test]
    fn only_confirmed_unbound_devices_skip_the_policy_mutex() {
        let mut settings = crate::settings::create_default_settings();
        let unbound = serde_json::json!({"trust_bound": false, "policy": null});
        assert_eq!(
            shield_supervisor_requires_policy_lock(&settings, &unbound),
            Ok(false)
        );
        assert_eq!(
            shield_supervisor_requires_policy_lock(
                &settings,
                &serde_json::json!({"trust_bound": true})
            ),
            Ok(true)
        );
        for response in [
            serde_json::json!({}),
            serde_json::json!({"trust_bound": null}),
            serde_json::json!({"trust_bound": false, "policy": {"stale": true}}),
        ] {
            assert!(shield_supervisor_requires_policy_lock(&settings, &response).is_err());
        }
        settings.policy.fleet_signing_key = Some("locally-pinned".into());
        assert!(shield_supervisor_requires_policy_lock(&settings, &unbound).is_err());
        settings.policy.fleet_signing_key = None;
        settings.policy.master_config_version = Some(3);
        assert!(shield_supervisor_requires_policy_lock(&settings, &unbound).is_err());
    }

    #[test]
    fn distinguishes_rejection_from_an_unreachable_service_without_exposing_details() {
        let rejected = shield_service_error(
            "service rejected request: forbidden (sensitive detail) [operation 12]",
        );
        assert!(rejected.contains("rejected"));
        assert!(!rejected.contains("sensitive detail"));
        assert!(
            shield_service_error("service connect failed: access denied")
                .contains("could not be reached")
        );
        assert!(
            shield_service_error("service rejected request: unknown_verb (x) [operation 1]")
                .contains("incompatible")
        );
        assert!(shield_service_error(
            "service rejected request: fleet_policy_unavailable (x) [operation 1]"
        )
        .contains("cannot read"));
    }
}

fn verify_shield_profile_against_service(
    settings: &crate::settings::AppSettings,
    response: &Value,
) -> Result<(), String> {
    let managed = response
        .get("trust_bound")
        .and_then(Value::as_bool)
        .ok_or("service Fleet trust state is unavailable")?;
    if !managed {
        if response.get("policy").is_some_and(|value| !value.is_null())
            || settings
                .policy
                .fleet_signing_key
                .as_deref()
                .is_some_and(|key| !key.is_empty())
            || settings.policy.master_config_version.unwrap_or(0) > 0
        {
            return Err("service and local Fleet trust state disagree".into());
        }
        return Ok(());
    }
    let pinned = settings
        .policy
        .fleet_signing_key
        .as_deref()
        .filter(|key| !key.is_empty())
        .ok_or("this Windows profile lacks the machine Fleet signing key")?;
    if settings.policy.master_config_version.unwrap_or(0) == 0 {
        return Err(SHIELD_EPOCH_MISSING.into());
    }
    let envelope: wincmd_shared::fleet::PolicyEnvelope =
        serde_json::from_value(response.get("policy").cloned().unwrap_or(Value::Null))
            .map_err(|_| SHIELD_POLICY_UNAVAILABLE.to_string())?;
    if envelope.signer_key != pinned
        || envelope.device_id.0 != settings.device_id
        || envelope.enrollment_generation.is_none()
        || !wincmd_shared::fleet::verify_signature_b64(
            pinned,
            &envelope.preimage(),
            &envelope.signature,
        )
    {
        return Err("service Shield policy identity is not verified".into());
    }
    let Some(epoch) = envelope.config.as_ref() else {
        return Err("protected Fleet Shield configuration is unavailable".into());
    };
    if epoch.version != i64::from(settings.policy.master_config_version.unwrap_or(0)) {
        return Err(SHIELD_EPOCH_NOT_ADOPTED.into());
    }
    let Some(signed_shield) = epoch.config_json.pointer("/privacy/privacyShield") else {
        return Ok(());
    };
    let signed_fields = signed_shield
        .as_object()
        .ok_or("signed Shield policy is malformed")?;
    let stored = serde_json::to_value(&settings.ideal.privacy.privacy_shield)
        .map_err(|_| "stored Shield settings are unavailable")?;
    if signed_fields
        .iter()
        .any(|(key, value)| stored.get(key) != Some(value))
    {
        return Err("this Windows profile retains stale Shield settings".into());
    }
    Ok(())
}

/// Fetch the latest signed policy epoch the Pro agent has pulled, verify it
/// against the pinned fleet key, and apply it (values + locked paths) via the
/// signature-checking `apply_verified_admin_config`. This is the Free side of the
/// one-way-IPC policy-apply loop (Pro caches the epoch; Free pulls + applies).
///
/// Fail-closed: refuses to apply when no fleet key is pinned, and skips an epoch
/// that is not strictly newer than the one already applied (monotonic).
/// Returns `{ applied: bool, reason?, version? }`.
/// KT: the apply loop calls fleet_apply_pending_epoch_typed() for error classification.
/// This Tauri command exists for direct frontend/test invocation only.
#[tauri::command]
pub async fn fleet_apply_pending_epoch() -> Result<serde_json::Value, String> {
    fleet_apply_pending_epoch_typed()
        .await
        .map_err(|e| e.to_string())
}

/// Internal (typed) wrapper for fleet_update_posture_snapshot.
/// Returns `ApplyError::TransportFailure` only when the dispatch IPC fails at the
/// transport level; other errors are `ApplyError::PolicyError`.
pub async fn fleet_update_posture_snapshot_typed() -> Result<serde_json::Value, ApplyError> {
    crate::license::require_service_feature("fleet").map_err(ApplyError::PolicyError)?;
    let settings = crate::settings::read_settings().map_err(ApplyError::PolicyError)?;
    let settings_hash = crate::settings::get_settings_hash().map_err(ApplyError::PolicyError)?;
    let settings_value = serde_json::to_value(&settings)
        .map_err(|e| ApplyError::PolicyError(format!("settings serialization failed: {e}")))?;
    let mut flat = Map::new();
    if let Some(ideal) = settings_value.get("ideal") {
        flatten_reportable_preferences("", ideal, &mut flat);
    }
    let args = serde_json::json!({
        "settingsHash": settings_hash,
        "toggleStates": Value::Object(flat),
    });
    crate::sidecar::dispatch_paid_command("fleet_agent_set_posture", args)
        .await
        .map_err(|e| {
            if is_transport_err(&e) {
                ApplyError::TransportFailure(e)
            } else {
                ApplyError::PolicyError(e)
            }
        })
}

fn should_report_preference_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    ![
        "pin",
        "hash",
        "phrase",
        "word",
        "key",
        "token",
        "secret",
        "path",
        "paths",
        "serverurl",
        "signingkeypub",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn flatten_reportable_preferences(prefix: &str, value: &Value, out: &mut Map<String, Value>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let path = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                flatten_reportable_preferences(&path, child, out);
            }
        }
        Value::Array(_) => {
            if !prefix.is_empty() && should_report_preference_path(prefix) {
                out.insert(prefix.to_string(), value.clone());
            }
        }
        Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Null => {
            if !prefix.is_empty() && should_report_preference_path(prefix) {
                out.insert(prefix.to_string(), value.clone());
            }
        }
    }
}

/// Push a redacted settings snapshot to Pro so the next fleet posture heartbeat
/// can include actual preference values for admin drift detection.
/// KT: the apply loop calls fleet_update_posture_snapshot_typed() for error
/// classification. This Tauri command exists for direct frontend/test invocation.
#[tauri::command]
pub async fn fleet_update_posture_snapshot() -> Result<serde_json::Value, String> {
    fleet_update_posture_snapshot_typed()
        .await
        .map_err(|e| e.to_string())
}

/// Send a privacy-shield *state* transition to the dedicated Fleet agent.
/// This payload intentionally carries no frame, image, application content, or
/// camera identifier. The Pro agent persists/delivers only this small status
/// record to the Fleet console.
#[tauri::command]
pub async fn fleet_report_privacy_shield_status(
    app: tauri::AppHandle,
    status: String,
    detail: Option<String>,
    command_id: Option<String>,
) -> Result<serde_json::Value, String> {
    // This is a device-status receipt, not a per-user Fleet operation. The
    // authenticated Pro agent owns delivery and device identity; a stale
    // Windows-user settings cache must not hide a running local detector or
    // leave a Fleet command applying forever.
    // A running receipt is not enough to prove a mode-sensitive Fleet Start.
    // Re-read the detector's own applied command-line state at the bridge so
    // both the headless native supervisor and the WebView sender carry the
    // same bounded truth. `None` is intentionally preserved when WMI cannot
    // expose the process command line: Pro/Fleet will then refuse Verified
    // rather than guessing from desired state or settings cache.
    let read_back = if matches!(
        status.as_str(),
        "running_fleet_session" | "running_local_session" | "running" | "started"
    ) {
        privacy_shield_status(&app).await.ok()
    } else {
        None
    };
    let mode = read_back.as_ref().and_then(fleet_shield_reported_mode);
    crate::sidecar::dispatch_paid_command(
        "fleet_agent_privacy_shield_status",
        serde_json::json!({
            "status": status,
            "detail": detail,
            "commandId": command_id,
            "mode": mode,
            "framesUploaded": false,
        }),
    )
    .await
}

/// Pull the Privacy Shield's admin-desired on/off + mode from the Fleet
/// server via the Pro sidecar's cached check-in state (`CheckinResponse
/// .shield_state`), and mirror it into local settings as
/// `app.fleet.shieldDesiredState` so the UI (PrivacyShieldCard's Stop-button
/// lock + alert-mode segmented toggle) can read it without its own poll
/// cycle. This is a SEPARATE, non-`policy_epoch`-versioned channel — see
/// `ShieldDesiredState`'s doc in `fleet-proto` — so calling this never
/// touches `policy.masterConfigVersion` or triggers a config-drift check.
/// Returns the resolved state (or `null` when the org has none / the device
/// isn't fleet-managed) so callers can react immediately without a settings
/// re-read.
#[tauri::command]
pub async fn fleet_sync_shield_state() -> Result<serde_json::Value, String> {
    // The signed state comes from the machine-scoped Pro agent. Do not use a
    // profile-local `app.fleet.enabled` cache as an authority check: a second
    // Windows user can be Not Linked while the device agent is connected.
    let resp =
        crate::sidecar::dispatch_paid_command("fleet_agent_shield_state", serde_json::Value::Null)
            .await?;
    let state = resp
        .get("shieldState")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    crate::settings::patch_settings(serde_json::json!({
        "app": { "fleet": { "shieldDesiredState": state } }
    }))?;
    Ok(state)
}

async fn fleet_sync_authoritative_shield_state() -> Result<serde_json::Value, String> {
    fleet_sync_authoritative_shield_state_with(None, false).await
}

async fn fleet_sync_authoritative_shield_state_with(
    expected_precommit: Option<&wincmd_shared::fleet::PolicyEnvelope>,
    allow_detargeted_stop: bool,
) -> Result<serde_json::Value, String> {
    let handoff =
        crate::sidecar::dispatch_paid_command("fleet_agent_shield_state", serde_json::Value::Null)
            .await?;
    let service = crate::svc_client::call("svc.fleet.get_policy", serde_json::json!({})).await?;
    let settings = crate::settings::read_settings()?;
    let state = authoritative_shield_state(
        &settings,
        &service,
        &handoff,
        expected_precommit,
        allow_detargeted_stop,
    )?;
    crate::settings::patch_settings(serde_json::json!({
        "app": { "fleet": { "shieldDesiredState": state } }
    }))?;
    Ok(state)
}

fn authoritative_shield_state(
    settings: &crate::settings::AppSettings,
    service: &Value,
    handoff: &Value,
    expected_precommit: Option<&wincmd_shared::fleet::PolicyEnvelope>,
    allow_detargeted_stop: bool,
) -> Result<Value, String> {
    if let Some(expected) = expected_precommit {
        if service.get("trust_bound").and_then(Value::as_bool) != Some(true) {
            return Err("protected Fleet Shield trust is unavailable".into());
        }
        validate_cached_shield_envelope(settings, expected)?;
        let actual: wincmd_shared::fleet::PolicyEnvelope =
            serde_json::from_value(service.get("policy").cloned().unwrap_or(Value::Null))
                .map_err(|_| "protected Fleet Shield policy is unavailable".to_string())?;
        if &actual != expected {
            return Err("protected Fleet Shield policy changed before commit".into());
        }
    } else if allow_detargeted_stop {
        if service.get("trust_bound").and_then(Value::as_bool) != Some(true) {
            return Err("protected Fleet Shield trust is unavailable".into());
        }
        let envelope: wincmd_shared::fleet::PolicyEnvelope =
            serde_json::from_value(service.get("policy").cloned().unwrap_or(Value::Null))
                .map_err(|_| "protected Fleet Shield policy is unavailable".to_string())?;
        validate_cached_shield_envelope(settings, &envelope)?;
        if envelope.config.is_some()
            || !envelope.shield.as_ref().is_some_and(|shield| {
                !shield.enabled
                    && shield.command_id.as_deref().is_some_and(|id| {
                        uuid::Uuid::parse_str(id)
                            .ok()
                            .is_some_and(|uuid| !uuid.is_nil() && uuid.to_string() == id)
                    })
            })
        {
            return Err("a protected signed de-targeted Stop is unavailable".into());
        }
    } else {
        verify_shield_profile_against_service(settings, service)?;
    }
    if handoff.get("policyAvailable").and_then(Value::as_bool) != Some(true) {
        return Err("Fleet Shield policy handoff is unavailable".into());
    }
    let envelope: wincmd_shared::fleet::PolicyEnvelope =
        serde_json::from_value(service.get("policy").cloned().unwrap_or(Value::Null))
            .map_err(|_| "protected Fleet Shield policy is unavailable".to_string())?;
    let revision = handoff
        .get("shieldRevision")
        .and_then(Value::as_i64)
        .ok_or("Fleet Shield handoff revision is unavailable")?;
    if revision != envelope.shield_revision
        || handoff.get("orgId").and_then(Value::as_str) != Some(envelope.org_id.0.as_str())
        || handoff.get("deviceId").and_then(Value::as_str) != Some(envelope.device_id.0.as_str())
        || handoff.get("enrollmentGeneration").and_then(Value::as_str)
            != envelope.enrollment_generation.as_deref()
        || handoff.get("configRevision").and_then(Value::as_i64) != envelope.config_revision
        || handoff.get("resolutionRevision").and_then(Value::as_i64) != envelope.resolution_revision
    {
        return Err(
            SHIELD_HANDOFF_MISMATCH.into(),
        );
    }
    let state_value = handoff
        .get("shieldState")
        .cloned()
        .ok_or("Fleet Shield state is unavailable")?;
    let state = parse_fleet_shield_state(state_value.clone())?;
    let signed = envelope
        .shield
        .as_ref()
        .map(|shield| crate::settings::FleetShieldDesiredState {
            enabled: shield.enabled,
            mode: shield.mode.clone(),
            revision: shield.revision,
            updated_at: shield.updated_at.clone(),
            command_id: shield.command_id.clone(),
        });
    if state != signed {
        return Err("Fleet Shield handoff does not match protected signed state".into());
    }
    Ok(state_value)
}

/// Run the device-side Fleet Privacy Shield policy loop independently of the
/// WebView.  A scheduled/tray WinCommander instance deliberately has no main
/// window, so a React-only supervisor would otherwise receive a signed policy
/// but never apply it.  The policy itself remains authenticated by Pro; this
/// loop only consumes Pro's cached, verified desired state and uses the same
/// backend command boundary as the Privacy Shield card.
pub fn start_privacy_shield_policy_supervisor(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let reported_for_command = Arc::new(Mutex::new(std::collections::BTreeSet::new()));
        let mut agent_epoch = crate::sidecar::fleet_agent_session_epoch();
        let mut backoff = ShieldTickBackoff::default();
        let mut retry_epoch = SHIELD_RETRY_EPOCH.load(std::sync::atomic::Ordering::SeqCst);
        let mut camera = CameraObservationTracker::default();
        loop {
            // Pro keeps its "ever reported" Shield state in memory only. After
            // the agent process restarts, local observations already sent must
            // be sent again, so forget their de-duplication keys.
            let epoch = crate::sidecar::fleet_agent_session_epoch();
            if epoch != agent_epoch {
                agent_epoch = epoch;
                backoff.reset();
                if let Ok(mut reported) = reported_for_command.lock() {
                    forget_local_observations(&mut reported);
                }
                camera.reset();
            }
            let fleet_linked = crate::settings::read_settings()
                .map(|settings| settings.app.fleet.enabled)
                .unwrap_or(false);
            let mut apply_rejection = "n/a";
            let tick = shield_tick_with(
                async {
                    let (result, rejection) = with_shield_service_rejection(
                        apply_fleet_privacy_shield_policy_locked(&app, &reported_for_command),
                    )
                    .await;
                    apply_rejection = rejection;
                    result
                },
                fleet_linked,
                || shield_status_only_observation(&app, &reported_for_command),
            )
            .await;
            if let Err(error) = &tick {
                note_shield_deferral(error);
                if shield_blocked_by_session(error, apply_rejection) {
                    if let Err(report_error) =
                        report_session_blocked_shield_request(&app, &reported_for_command).await
                    {
                        crate::log_message(
                            "warn",
                            &format!("[FleetPrivacyShield] blocked request report deferred: {report_error}"),
                        );
                    }
                }
                // Stepping aside for the epoch apply or another lock holder is
                // routine and silent. Anything else is retried; never claim an
                // unobserved local state to Fleet.
                if classify_shield_failure(error) != ShieldFailure::Yielded {
                    crate::log_message(
                        "warn",
                        &format!("[FleetPrivacyShield] policy tick deferred: {error}"),
                    );
                }
            }
            camera_observation_tick_with(
                &mut camera,
                std::time::Instant::now(),
                || camera_observation_gate(fleet_linked),
                || privacy_shield_status(&app),
                |status| send_camera_observation(&app, status),
            )
            .await;
            if let Err(error) = report_pending_shield_refresh_observations(&app).await {
                // Stepping aside for the epoch apply is routine and silent.
                if classify_shield_failure(&error) != ShieldFailure::Yielded {
                    crate::log_message(
                        "warn",
                        &format!("[FleetPrivacyShield] native refresh deferred: {error}"),
                    );
                }
            }
            // Sleep in short slices so freshly established trust ends a long
            // back-off at once instead of after up to five minutes.
            let mut remaining = backoff.next_delay(&tick);
            while !remaining.is_zero() {
                let slice = remaining.min(SHIELD_TICK_INTERVAL);
                tokio::time::sleep(slice).await;
                remaining -= slice;
                let latest = SHIELD_RETRY_EPOCH.load(std::sync::atomic::Ordering::SeqCst);
                if latest != retry_epoch {
                    retry_epoch = latest;
                    backoff.reset();
                    break;
                }
            }
        }
    });
}

const SHIELD_TICK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);
const SHIELD_TICK_MAX_BACKOFF: std::time::Duration = std::time::Duration::from_secs(300);
const SHIELD_HANDOFF_MISMATCH: &str =
    "Fleet Shield handoff does not match protected policy identity or revision";
const SHIELD_SESSION_UNCONFIRMED: &str = "Shield policy requires one confirmed Windows user session";
const SHIELD_EPOCH_NOT_ADOPTED: &str = "this Windows profile has not adopted the current Fleet epoch";
const SHIELD_EPOCH_MISSING: &str = "this Windows profile lacks the current Fleet epoch";
const SHIELD_POLICY_UNAVAILABLE: &str = "service Shield policy is unavailable";
const SHIELD_YIELDED: &str = "Shield policy yielded to the Fleet epoch apply";
const SHIELD_BUSY: &str = "Shield policy is busy in another operation";

/// Shield tick failures the supervisor treats differently.
#[derive(Debug, PartialEq, Eq)]
enum ShieldFailure {
    /// Service trust and the agent's enrollment disagree; only a trust repair
    /// or re-enrollment clears it.
    HandoffMismatch,
    /// The profile has not adopted the signed Fleet epoch the service holds;
    /// only the epoch apply pass clears it, so request one and back off.
    EpochNotAdopted,
    /// The service holds no readable Shield policy yet.
    PolicyUnavailable,
    /// More than one interactive session: one machine agent cannot be told
    /// which session's detector to report.
    SessionUnconfirmed,
    /// The tick stepped aside for the epoch apply pass or another holder of
    /// the machine lock. No service call was made.
    Yielded,
    Other,
}

fn classify_shield_failure(error: &str) -> ShieldFailure {
    match error {
        SHIELD_HANDOFF_MISMATCH => ShieldFailure::HandoffMismatch,
        SHIELD_EPOCH_NOT_ADOPTED | SHIELD_EPOCH_MISSING => ShieldFailure::EpochNotAdopted,
        SHIELD_POLICY_UNAVAILABLE => ShieldFailure::PolicyUnavailable,
        SHIELD_SESSION_UNCONFIRMED => ShieldFailure::SessionUnconfirmed,
        SHIELD_YIELDED | SHIELD_BUSY => ShieldFailure::Yielded,
        _ => ShieldFailure::Other,
    }
}

/// Bumped whenever trust was just (re)established, so the supervisor retries
/// at the normal interval instead of waiting out a long back-off.
static SHIELD_RETRY_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn request_shield_retry() {
    SHIELD_RETRY_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// The epoch apply pass (the only writer of the profile's adopted epoch) is
/// waiting for or holding the Shield machine lock. The background Shield tick
/// must not take that lock, or make service calls under it, meanwhile.
static EPOCH_APPLY_PRIORITY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct EpochApplyPriority;

impl EpochApplyPriority {
    fn claim() -> Self {
        EPOCH_APPLY_PRIORITY.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self
    }
}

impl Drop for EpochApplyPriority {
    fn drop(&mut self) {
        EPOCH_APPLY_PRIORITY.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

fn epoch_apply_priority_active() -> bool {
    EPOCH_APPLY_PRIORITY.load(std::sync::atomic::Ordering::SeqCst) > 0
}

/// The process-wide adoption signal. Unit tests run in parallel threads and
/// several of them request adoption (e.g. a Pro device-state notice), so each
/// test thread gets its own signal and one test cannot see another's request.
fn epoch_adoption() -> &'static tokio::sync::Notify {
    #[cfg(not(test))]
    {
        static EPOCH_ADOPTION: tokio::sync::Notify = tokio::sync::Notify::const_new();
        &EPOCH_ADOPTION
    }
    #[cfg(test)]
    {
        thread_local! {
            static EPOCH_ADOPTION: &'static tokio::sync::Notify =
                Box::leak(Box::new(tokio::sync::Notify::new()));
        }
        EPOCH_ADOPTION.with(|notify| *notify)
    }
}

/// Ask the epoch apply loop to run now instead of at its next 60 s tick. A
/// request made while the loop is busy is remembered (one permit).
pub(crate) fn request_epoch_adoption() {
    epoch_adoption().notify_one();
}

/// Resolves when an adoption pass has been requested.
pub(crate) async fn epoch_adoption_requested() {
    epoch_adoption().notified().await;
}

/// The Shield tick's way into the machine lock: never behind, or ahead of,
/// the epoch apply pass, and never queued. A refusal means "try next tick".
fn acquire_tick_shield_lock() -> Result<crate::paths::MachineStateLock, String> {
    if epoch_apply_priority_active() {
        return Err(SHIELD_YIELDED.into());
    }
    crate::paths::try_acquire_machine_state_lock("fleet-shield-policy").map_err(|error| {
        if error == "machine-state operation is busy; retry shortly" {
            SHIELD_BUSY.to_string()
        } else {
            error
        }
    })
}

/// Reactions to a failed tick that do not depend on the next one.
fn note_shield_deferral(error: &str) {
    if classify_shield_failure(error) == ShieldFailure::EpochNotAdopted {
        // Adoption is the only thing that clears this: run the apply pass now.
        request_epoch_adoption();
    }
}

/// A handoff generation mismatch, an unadopted epoch or a missing service
/// policy cannot clear by retrying every 5 s, which only loads the service.
/// Back off exponentially (5 s, 10 s, ... capped at 5 min); a success, an
/// unrelated error, a restarted agent, or newly established trust resets to
/// the normal interval. A tick that merely yielded changes nothing.
#[derive(Default)]
struct ShieldTickBackoff {
    deferrals: u32,
}

impl ShieldTickBackoff {
    fn next_delay(&mut self, result: &Result<(), String>) -> std::time::Duration {
        match result.as_ref().map_err(|error| classify_shield_failure(error)) {
            Err(
                ShieldFailure::HandoffMismatch
                | ShieldFailure::EpochNotAdopted
                | ShieldFailure::PolicyUnavailable,
            ) => {
                self.deferrals = self.deferrals.saturating_add(1);
                let factor = 1u32 << self.deferrals.min(6);
                (SHIELD_TICK_INTERVAL * factor).min(SHIELD_TICK_MAX_BACKOFF)
            }
            Err(ShieldFailure::Yielded) => SHIELD_TICK_INTERVAL,
            _ => {
                self.deferrals = 0;
                SHIELD_TICK_INTERVAL
            }
        }
    }

    fn reset(&mut self) {
        self.deferrals = 0;
    }
}

/// Local observations carry no command id, so their keys start with ':'.
fn forget_local_observations(reported: &mut std::collections::BTreeSet<String>) {
    reported.retain(|key| !key.starts_with(':'));
}

/// The bounded Fleet status for what this machine's detector is doing.
fn local_observation_status(local: &serde_json::Value) -> Result<&'static str, String> {
    if fleet_shield_running_state(local)? {
        Ok("running") // Existing process has no verified launch origin.
    } else {
        Ok(fleet_shield_camera_issue(local).unwrap_or("stopped"))
    }
}

/// Read-only reporting: read the detector's own status and send the
/// status-only observation. It applies no policy, starts or stops nothing and
/// acknowledges no desired state, so it needs no protected-service trust. It
/// takes the same machine lock as a policy transaction (so it never overlaps
/// another session's Shield work) and reports nothing unless exactly one
/// interactive session exists, because one machine agent cannot tell which
/// session's detector a status would describe.
async fn shield_status_only_observation(
    app: &tauri::AppHandle,
    reported: &Arc<Mutex<std::collections::BTreeSet<String>>>,
) -> Result<(), String> {
    let runtime = tokio::runtime::Handle::current();
    let app = app.clone();
    let reported = Arc::clone(reported);
    tokio::task::spawn_blocking(move || {
        let _guard = acquire_tick_shield_lock()?;
        runtime.block_on(status_only_observation_with(
            require_single_interactive_shield_session,
            privacy_shield_status(&app),
            |status| report_fleet_shield_local_observation(app.clone(), &reported, status),
        ))
    })
    .await
    .map_err(|error| format!("Shield observation worker failed: {error}"))?
}

/// The testable body of the status-only observation: guard, read, report.
async fn status_only_observation_with<G, R, F>(guard: G, read: R, report: F) -> Result<(), String>
where
    G: FnOnce() -> Result<(), String>,
    R: std::future::Future<Output = Result<serde_json::Value, String>>,
    F: FnOnce(&'static str),
{
    guard()?;
    let local = read.await?;
    report(local_observation_status(&local)?);
    Ok(())
}

const CAMERA_PROBE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);
const CAMERA_LINK_RECHECK: std::time::Duration = std::time::Duration::from_secs(15);

/// Request-free camera availability. Sent once after start, after the Pro
/// agent restarts or the device links, and whenever it changes. Unlike the
/// status-only observation it needs neither one interactive session nor the
/// per-user Fleet flag: it says only whether this device has a usable camera.
#[derive(Default)]
struct CameraObservationTracker {
    last_sent: Option<&'static str>,
    next_probe: Option<std::time::Instant>,
}

impl CameraObservationTracker {
    fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Closed camera vocabulary from the detector's own status read. `None` when
/// the read failed or a starting detector left the camera unprobed.
fn camera_observation_status(status: &serde_json::Value) -> Option<&'static str> {
    let flag = |key: &str| status.get(key).and_then(serde_json::Value::as_bool);
    if flag("error") == Some(true) {
        return None;
    }
    if flag("running") == Some(true) || flag("cameraAvailable") == Some(true) {
        return Some("camera_observed_available");
    }
    if flag("detectorProcessRunning") == Some(true) {
        return None;
    }
    Some(match status.get("cameraStatus").and_then(serde_json::Value::as_str) {
        Some("hardware_unavailable") => "camera_observed_hardware_unavailable",
        Some("windows_camera_policy_denied") => "camera_observed_windows_camera_policy_denied",
        Some("app_camera_permission_denied") => "camera_observed_app_camera_permission_denied",
        _ => "camera_observed_status_unknown",
    })
}

async fn camera_observation_tick_with<G, GF, R, RF, S, SF>(
    tracker: &mut CameraObservationTracker,
    now: std::time::Instant,
    gate: G,
    read: R,
    send: S,
) where
    G: FnOnce() -> GF,
    GF: std::future::Future<Output = bool>,
    R: FnOnce() -> RF,
    RF: std::future::Future<Output = Result<serde_json::Value, String>>,
    S: FnOnce(&'static str) -> SF,
    SF: std::future::Future<Output = Result<(), String>>,
{
    if tracker.next_probe.is_some_and(|at| now < at) {
        return;
    }
    if !gate().await {
        // Not linked: send again once the device links.
        tracker.last_sent = None;
        tracker.next_probe = Some(now + CAMERA_LINK_RECHECK);
        return;
    }
    tracker.next_probe = Some(now + CAMERA_PROBE_INTERVAL);
    let Ok(status) = read().await else {
        return;
    };
    let Some(observation) = camera_observation_status(&status) else {
        return;
    };
    if tracker.last_sent == Some(observation) {
        return;
    }
    match send(observation).await {
        Ok(()) => tracker.last_sent = Some(observation),
        // An older Pro agent cannot take it; try again after it restarts.
        Err(error) if error.contains("unknown privacy-shield status") => {
            tracker.last_sent = Some(observation)
        }
        Err(_) => {}
    }
}

/// Machine-scoped link check: the per-user flag, or a verified Fleet policy
/// binding held by the device's Pro agent (another Windows user linked it).
async fn camera_observation_gate(fleet_linked: bool) -> bool {
    fleet_linked
        || crate::sidecar::dispatch_paid_command("fleet_agent_shield_state", serde_json::Value::Null)
            .await
            .ok()
            .and_then(|state| state.get("policyAvailable").and_then(serde_json::Value::as_bool))
            == Some(true)
}

async fn send_camera_observation(app: &tauri::AppHandle, status: &'static str) -> Result<(), String> {
    tokio::time::timeout(
        std::time::Duration::from_secs(15),
        fleet_report_privacy_shield_status(app.clone(), status.to_string(), None, None),
    )
    .await
    .map_err(|_| "camera observation timed out".to_string())?
    .map(|_| ())
}

/// The tick failed because no Windows session on this device can run a Fleet
/// Shield request: several sessions exist (each refuses), or the service
/// accepts Shield calls only from another, active console session.
fn shield_blocked_by_session(error: &str, service_rejection: &str) -> bool {
    classify_shield_failure(error) == ShieldFailure::SessionUnconfirmed
        || (service_rejection == "peer_wrong_session"
            && error == shield_service_error("service rejected request: forbidden "))
}

/// A Stop with no detector anywhere on the device is already satisfied;
/// anything else this session cannot carry out fails with a closed reason.
fn session_blocked_request_status(enabled: bool, stop_satisfied: bool) -> &'static str {
    if !enabled && stop_satisfied {
        "stopped"
    } else {
        "session_unavailable"
    }
}

fn session_blocked_request_reported(
    reported: &Arc<Mutex<std::collections::BTreeSet<String>>>,
    command_id: &str,
) -> bool {
    reported.lock().is_ok_and(|reported| {
        ["stopped", "session_unavailable"]
            .iter()
            .any(|status| reported.contains(&fleet_shield_report_key(Some(command_id), status)))
    })
}

/// Give the current Fleet Shield request one terminal answer instead of
/// deferring it forever. Only what is reported changes: nothing is started,
/// stopped or trusted, and Pro still accepts only its own current request id.
async fn report_session_blocked_shield_request(
    app: &tauri::AppHandle,
    reported: &Arc<Mutex<std::collections::BTreeSet<String>>>,
) -> Result<(), String> {
    let handoff =
        crate::sidecar::dispatch_paid_command("fleet_agent_shield_state", serde_json::Value::Null)
            .await?;
    let state = handoff.get("shieldState").cloned().unwrap_or(serde_json::Value::Null);
    let Some(state) = parse_fleet_shield_state(state)? else {
        return Ok(());
    };
    let Some(command_id) = state
        .command_id
        .as_deref()
        .filter(|id| uuid::Uuid::parse_str(id).is_ok())
    else {
        return Ok(());
    };
    if session_blocked_request_reported(reported, command_id) {
        return Ok(());
    }
    let stop_satisfied = !state.enabled && shield_stopped_on_device(app).await;
    let status = session_blocked_request_status(state.enabled, stop_satisfied);
    // Pro accepts this only while the request still waits for its answer.
    report_fleet_shield_once_with(
        app.clone(),
        reported,
        Some(command_id),
        status,
        legacy_shield_status_fallback(status, Some(state.enabled)),
    );
    Ok(())
}

/// No detector in this session (not even a starting one) and no other
/// signed-in Windows user whose session could hold one.
async fn shield_stopped_on_device(app: &tauri::AppHandle) -> bool {
    let Ok(local) = privacy_shield_status(app).await else {
        return false;
    };
    local.get("detectorProcessRunning").and_then(serde_json::Value::as_bool) == Some(false)
        && fleet_shield_running_state(&local) == Ok(false)
        && no_other_signed_in_session() == Ok(true)
}

fn no_other_signed_in_session() -> Result<bool, String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::RemoteDesktop::{
            WTSEnumerateSessionsW, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName,
            WTS_CURRENT_SERVER_HANDLE,
        };
        let current = current_shield_session_id()?;
        let mut sessions = std::ptr::null_mut();
        let mut count = 0u32;
        if unsafe {
            WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut sessions, &mut count)
        } == 0
        {
            return Err("Shield Windows session enumeration is unavailable".into());
        }
        let others: Result<Vec<u32>, String> = if count > 256 || (count > 0 && sessions.is_null()) {
            Err("Shield Windows session enumeration is invalid".into())
        } else if count == 0 {
            Ok(Vec::new())
        } else {
            Ok(unsafe { std::slice::from_raw_parts(sessions, count as usize) }
                .iter()
                .map(|row| row.SessionId)
                .filter(|id| *id != 0 && *id != current)
                .collect())
        };
        if !sessions.is_null() {
            unsafe { WTSFreeMemory(sessions.cast()) };
        }
        for session in others? {
            let mut user = std::ptr::null_mut();
            let mut bytes = 0u32;
            let ok = unsafe {
                WTSQuerySessionInformationW(
                    WTS_CURRENT_SERVER_HANDLE,
                    session,
                    WTSUserName,
                    &mut user,
                    &mut bytes,
                )
            };
            // An empty name is a sign-in screen or service session.
            let signed_in = ok != 0 && !user.is_null() && bytes >= 2 && unsafe { *user } != 0;
            if !user.is_null() {
                unsafe { WTSFreeMemory(user.cast()) };
            }
            if ok == 0 {
                return Err("Shield Windows session user is unavailable".into());
            }
            if signed_in {
                return Ok(false);
            }
        }
        Ok(true)
    }
    #[cfg(not(windows))]
    {
        Ok(true)
    }
}

/// One supervisor tick. Policy apply stays gated by the protected service; if
/// it fails (service rejection, handoff mismatch) on a linked device, only the
/// status-only observation runs, so Fleet still learns the Shield state. The
/// apply error is always returned unchanged.
async fn shield_tick_with<A, O, OF>(apply: A, fleet_linked: bool, observe: O) -> Result<(), String>
where
    A: std::future::Future<Output = Result<(), String>>,
    O: FnOnce() -> OF,
    OF: std::future::Future<Output = Result<(), String>>,
{
    let error = match apply.await {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    if fleet_linked
        && !matches!(
            classify_shield_failure(&error),
            ShieldFailure::SessionUnconfirmed | ShieldFailure::Yielded
        )
    {
        if let Err(observe_error) = observe().await {
            crate::log_message(
                "warn",
                &format!("[FleetPrivacyShield] status-only observation deferred: {observe_error}"),
            );
        }
    }
    Err(error)
}

async fn apply_fleet_privacy_shield_policy_locked(
    app: &tauri::AppHandle,
    reported: &Arc<Mutex<std::collections::BTreeSet<String>>>,
) -> Result<(), String> {
    // An unlinked device has no Fleet transaction to serialize. In particular,
    // do not hold the machine mutex while bootstrapping an unused Pro sidecar.
    // The protected service response, never the profile's enabled checkbox,
    // decides this; bound devices are reverified inside the locked transaction.
    if !service_shield_profile_is_bound().await? {
        return Ok(());
    }
    let runtime = tokio::runtime::Handle::current();
    let app = app.clone();
    let reported = Arc::clone(reported);
    tokio::task::spawn_blocking(move || {
        let _guard = acquire_tick_shield_lock()?;
        runtime.block_on(apply_fleet_privacy_shield_policy(&app, &reported))
    })
    .await
    .map_err(|error| format!("Shield supervisor worker failed: {error}"))?
}

fn fleet_shield_report_key(command_id: Option<&str>, status: &str) -> String {
    format!("{}:{status}", command_id.unwrap_or(""))
}

fn single_shield_session_matches(current: u32, sessions: &[u32]) -> bool {
    current != 0 && sessions == [current]
}

/// Until the SYSTEM service owns the effective Shield epoch, a per-user
/// settings overlay cannot safely coordinate simultaneous Windows sessions.
/// Count disconnected RDS sessions too: their detector may still be running.
pub(crate) fn current_shield_session_id() -> Result<u32, String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
        let mut current = 0u32;
        if unsafe { ProcessIdToSessionId(std::process::id(), &mut current) } == 0 || current == 0 {
            return Err("Shield Windows session identity is unavailable".into());
        }
        Ok(current)
    }
    #[cfg(not(windows))]
    {
        Ok(1)
    }
}

pub(crate) fn require_single_interactive_shield_session() -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::RemoteDesktop::{
            WTSActive, WTSConnected, WTSDisconnected, WTSEnumerateSessionsW, WTSFreeMemory,
            WTSIdle, WTS_CURRENT_SERVER_HANDLE,
        };
        let current = current_shield_session_id()?;
        let mut sessions = std::ptr::null_mut();
        let mut count = 0u32;
        if unsafe {
            WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut sessions, &mut count)
        } == 0
        {
            return Err("Shield Windows session enumeration is unavailable".into());
        }
        let result = if count > 256 || (count > 0 && sessions.is_null()) {
            Err("Shield Windows session enumeration is invalid".into())
        } else {
            let active: Vec<u32> = if count == 0 {
                Vec::new()
            } else {
                unsafe { std::slice::from_raw_parts(sessions, count as usize) }
                    .iter()
                    .filter(|row| {
                        row.SessionId != 0
                            && [WTSActive, WTSConnected, WTSDisconnected, WTSIdle]
                                .contains(&row.State)
                    })
                    .map(|row| row.SessionId)
                    .collect()
            };
            if single_shield_session_matches(current, &active) {
                Ok(())
            } else {
                Err(SHIELD_SESSION_UNCONFIRMED.into())
            }
        };
        if !sessions.is_null() {
            unsafe { WTSFreeMemory(sessions.cast()) };
        }
        result
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}

/// Only a Fleet-bound start reports to the single machine agent; an unmanaged
/// device can start Shield in any session. The refusal is worded for the card.
pub(crate) fn require_single_shield_session_for_start(
    profile: LocalShieldStartProfile,
) -> Result<(), String> {
    shield_start_session_check(profile, require_single_interactive_shield_session)
}

fn shield_start_session_check(
    profile: LocalShieldStartProfile,
    guard: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if profile == LocalShieldStartProfile::Unbound {
        return Ok(());
    }
    guard().map_err(|error| match error.as_str() {
        SHIELD_SESSION_UNCONFIRMED => "Fleet manages Privacy Shield on this device, so it can start only while one Windows user is signed in. Sign out the other session and try again.".to_string(),
        _ => error,
    })
}

async fn report_shield_policy_progress(
    transaction: &crate::settings::ShieldPolicyTransaction,
    stage: ShieldPolicyProgressStage,
    reason_code: Option<ShieldPolicyProgressReason>,
) -> Result<(), String> {
    let event = ShieldPolicyProgress {
        event_id: uuid::Uuid::new_v4().to_string(),
        attempt_id: transaction.attempt_id.clone(),
        epoch_version: i64::from(transaction.epoch_version),
        epoch_signature_hash: transaction.epoch_signature_hash.clone(),
        resolution_revision: transaction.resolution_revision,
        enrollment_generation: None,
        shield_revision: transaction.shield_revision,
        stage,
        sampled_at: chrono::Utc::now().to_rfc3339(),
        reason_code,
    };
    let args = serde_json::to_value(event)
        .map_err(|_| "Shield policy progress could not be encoded".to_string())?;
    crate::sidecar::dispatch_paid_command("fleet_agent_shield_policy_progress", args).await?;
    Ok(())
}

fn store_shield_policy_transaction(
    transaction: Option<&crate::settings::ShieldPolicyTransaction>,
) -> Result<(), String> {
    crate::settings::patch_settings(serde_json::json!({
        "app": { "fleet": { "privacyShieldPolicyTransaction": transaction } }
    }))?;
    Ok(())
}

async fn advance_shield_policy_progress(
    transaction: &mut crate::settings::ShieldPolicyTransaction,
    stage: ShieldPolicyProgressStage,
    reason_code: Option<ShieldPolicyProgressReason>,
) -> Result<(), String> {
    if transaction.last_stage == Some(ShieldPolicyProgressStage::Failed) {
        return Err("a failed Shield policy attempt cannot advance".into());
    }
    if transaction.last_stage == Some(ShieldPolicyProgressStage::Verified)
        && stage == ShieldPolicyProgressStage::Failed
    {
        return Err("a verified Shield policy attempt cannot fail retroactively".into());
    }
    if transaction.last_stage.is_some_and(|last| {
        last == stage
            || (stage != ShieldPolicyProgressStage::Failed
                && shield_stage_rank(last) >= shield_stage_rank(stage))
    }) {
        return Ok(());
    }
    report_shield_policy_progress(transaction, stage, reason_code).await?;
    transaction.last_stage = Some(stage);
    if stage == ShieldPolicyProgressStage::Failed {
        transaction.retry_not_before_ms = chrono::Utc::now().timestamp_millis() + 60_000;
    }
    store_shield_policy_transaction(Some(transaction))
}

fn shield_retry_is_due(transaction: &crate::settings::ShieldPolicyTransaction) -> bool {
    transaction.attempt_count < 3
        && chrono::Utc::now().timestamp_millis() >= transaction.retry_not_before_ms
}

fn stop_after_authority_check(started_by_attempt: bool, current: &Result<bool, String>) -> bool {
    started_by_attempt && !matches!(current, Ok(true))
}

fn require_no_unverified_recovery_detector(running: bool) -> Result<(), String> {
    if running {
        Err(
            "Shield recovery is waiting because the running detector's ownership is unverified"
                .into(),
        )
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShieldRecoveryCheckpoint {
    BeforeCommit,
    Committed,
    Superseded,
}

fn shield_recovery_checkpoint(
    transaction_epoch: u32,
    stored_epoch: u32,
) -> ShieldRecoveryCheckpoint {
    match stored_epoch.cmp(&transaction_epoch) {
        std::cmp::Ordering::Less => ShieldRecoveryCheckpoint::BeforeCommit,
        std::cmp::Ordering::Equal => ShieldRecoveryCheckpoint::Committed,
        std::cmp::Ordering::Greater => ShieldRecoveryCheckpoint::Superseded,
    }
}

fn shield_policy_intent_is_superseded(
    transaction: &crate::settings::ShieldPolicyTransaction,
    state: Option<&crate::settings::FleetShieldDesiredState>,
) -> bool {
    transaction.local_stop_requested
        || state.map_or(transaction.shield_revision != 0, |state| {
            state.revision != transaction.shield_revision
                || (transaction.was_running
                    && !state.enabled
                    && (transaction.was_fleet_owned
                        || transaction.pre_pause_mode.is_none()
                        || state.command_id.is_some()))
        })
}

fn shield_stage_rank(stage: ShieldPolicyProgressStage) -> u8 {
    match stage {
        ShieldPolicyProgressStage::Received => 0,
        ShieldPolicyProgressStage::Pausing => 1,
        ShieldPolicyProgressStage::Paused => 2,
        ShieldPolicyProgressStage::SettingsApplied => 3,
        ShieldPolicyProgressStage::Restarting => 4,
        ShieldPolicyProgressStage::Verifying => 5,
        ShieldPolicyProgressStage::Verified => 6,
        ShieldPolicyProgressStage::Failed => 7,
    }
}

fn parse_fleet_shield_state(
    value: serde_json::Value,
) -> Result<Option<crate::settings::FleetShieldDesiredState>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        serde_json::from_value(value)
            .map(Some)
            .map_err(|_| "Fleet Shield desired state is malformed".to_string())
    }
}

async fn prepare_shield_policy_transaction(
    current: &crate::settings::AppSettings,
    preview: &crate::settings::AppSettings,
    epoch_version: u32,
    epoch_signature_hash: &str,
    expected_envelope: &wincmd_shared::fleet::PolicyEnvelope,
    resolution_revision: i64,
) -> Result<crate::settings::ShieldPolicyTransaction, String> {
    require_single_interactive_shield_session()?;
    let app = crate::sidecar::app_handle()
        .ok_or_else(|| "WinCommander native Shield handle is unavailable".to_string())?;
    let state = fleet_sync_authoritative_shield_state_with(Some(expected_envelope), false).await?;
    let state = parse_fleet_shield_state(state)?;
    let native = privacy_shield_status(&app).await?;
    let running = fleet_shield_running_state(&native)?;
    let preserve_local = running
        && !current.app.fleet.privacy_shield_session_owned
        && state
            .as_ref()
            .is_none_or(|state| !state.enabled && state.command_id.is_none());
    if running && state.as_ref().is_some_and(|state| !state.enabled) && !preserve_local {
        return Err(
            "a newer Stop intent prevents pausing and restarting Shield for this policy".into(),
        );
    }
    let pre_pause_mode = if preserve_local {
        Some(
            fleet_shield_reported_mode(&native)
                .ok_or("active local Shield mode is unavailable; policy pause was not attempted")?,
        )
    } else {
        None
    };
    let pre_pause_native_options =
        if preserve_local {
            Some(fleet_shield_native_options(&native, true).ok_or(
                "active local Shield options are unavailable; policy pause was not attempted",
            )?)
        } else {
            None
        };
    let pre_pause_camera_index = if preserve_local {
        Some(
            native
                .get("cameraIndex")
                .and_then(serde_json::Value::as_u64)
                .filter(|index| *index <= 32)
                .ok_or(
                    "active local Shield camera is unavailable; policy pause was not attempted",
                )? as u32,
        )
    } else {
        None
    };
    let revision = state.as_ref().map_or(0, |state| state.revision);
    let previous = current.app.fleet.privacy_shield_policy_transaction.as_ref();
    if previous.is_some_and(|tx| tx.epoch_version > epoch_version) {
        return Err("a newer Shield policy transaction is already pending".to_string());
    }
    let expected_hash = fleet_shield_tuning_hash(&preview.ideal.privacy.privacy_shield);
    if previous.is_some_and(|tx| {
        tx.epoch_version == epoch_version
            && tx.last_stage == Some(ShieldPolicyProgressStage::Failed)
            && !shield_retry_is_due(tx)
    }) {
        return Err("Shield policy retry is deferred after failure".into());
    }
    let mut transaction = match previous {
        Some(tx)
            if tx.epoch_version == epoch_version
                && tx.epoch_signature_hash == epoch_signature_hash
                && tx.resolution_revision == resolution_revision
                && tx.expected_hash == expected_hash
                && tx.last_stage != Some(ShieldPolicyProgressStage::Failed) =>
        {
            tx.clone()
        }
        _ => crate::settings::ShieldPolicyTransaction {
            epoch_version,
            epoch_signature_hash: epoch_signature_hash.to_string(),
            resolution_revision,
            shield_revision: revision,
            attempt_id: uuid::Uuid::new_v4().to_string(),
            was_running: running || previous.is_some_and(|tx| tx.was_running),
            was_fleet_owned: previous
                .map_or(current.app.fleet.privacy_shield_session_owned, |tx| {
                    tx.was_fleet_owned
                }),
            owner_session_id: previous.and_then(|tx| tx.owner_session_id).or(if running {
                Some(current_shield_session_id()?)
            } else {
                None
            }),
            pre_pause_mode: previous
                .and_then(|tx| tx.pre_pause_mode.clone())
                .or(pre_pause_mode),
            pre_pause_camera_index: previous
                .and_then(|tx| tx.pre_pause_camera_index)
                .or(pre_pause_camera_index),
            pre_pause_native_options: previous
                .and_then(|tx| tx.pre_pause_native_options.clone())
                .or(pre_pause_native_options),
            local_stop_requested: previous.is_some_and(|tx| tx.local_stop_requested),
            attempt_count: previous
                .filter(|tx| tx.epoch_version == epoch_version)
                .map_or(1, |tx| tx.attempt_count.saturating_add(1).max(1)),
            retry_not_before_ms: 0,
            expected_hash,
            last_stage: None,
        },
    };
    // Durable intent precedes the first native change. A crash now leaves a
    // marker that blocks the old supervisor/autostart until this epoch resumes.
    store_shield_policy_transaction(Some(&transaction))?;
    if transaction.last_stage.is_none() {
        advance_shield_policy_progress(&mut transaction, ShieldPolicyProgressStage::Received, None)
            .await?;
    }
    if transaction.was_running {
        if running {
            if transaction.last_stage != Some(ShieldPolicyProgressStage::Paused) {
                advance_shield_policy_progress(
                    &mut transaction,
                    ShieldPolicyProgressStage::Pausing,
                    None,
                )
                .await?;
            }
            let stopped = crate::backend::run_backend_script_unlocked(
                app.clone(),
                "Stop-PrivacyShield".to_string(),
                HashMap::new(),
            )
            .await?;
            if stopped.get("success").and_then(serde_json::Value::as_bool) != Some(true) {
                advance_shield_policy_progress(
                    &mut transaction,
                    ShieldPolicyProgressStage::Failed,
                    Some(ShieldPolicyProgressReason::StopRejected),
                )
                .await?;
                return Err("Privacy Shield pause was rejected before policy commit".to_string());
            }
            let observed = privacy_shield_status(&app).await?;
            if fleet_shield_running_state(&observed)? {
                advance_shield_policy_progress(
                    &mut transaction,
                    ShieldPolicyProgressStage::Failed,
                    Some(ShieldPolicyProgressReason::StopNotObserved),
                )
                .await?;
                return Err(
                    "Privacy Shield pause was not observed before policy commit".to_string()
                );
            }
        }
        advance_shield_policy_progress(&mut transaction, ShieldPolicyProgressStage::Paused, None)
            .await?;
    }
    Ok(transaction)
}

/// Queue one lifecycle observation without allowing an unavailable/slow Fleet
/// reply to hold the local policy worker hostage.  A report is never treated
/// as the proof of a Shield transition: callers only queue a terminal state
/// after an independent local read-back.  The command id remains attached to
/// every retry, so Fleet can only complete the exact command it issued.
fn report_fleet_shield_once(
    app: tauri::AppHandle,
    reported_for_command: &Arc<Mutex<std::collections::BTreeSet<String>>>,
    command_id: Option<&str>,
    status: &str,
) {
    report_fleet_shield_once_with(
        app,
        reported_for_command,
        command_id,
        status,
        legacy_shield_status_fallback(status, None),
    );
}

/// What to send instead when an older Pro rejects `status` as unknown.
/// `start_failed` makes old Pro stop believing Shield runs and raise a failed
/// start, so it stands in only for a failure of a START request. A
/// `session_unavailable` STOP (or one whose direction is unknown) has no
/// truthful legacy equivalent: nothing is sent and old Pro keeps the request
/// pending, as before.
fn legacy_shield_status_fallback(status: &str, start_request: Option<bool>) -> Option<&'static str> {
    match status {
        "runtime_dependency_missing" | "model_download_failed" | "model_invalid" => {
            Some("start_failed")
        }
        "session_unavailable" if start_request == Some(true) => Some("start_failed"),
        _ => None,
    }
}

fn report_fleet_shield_once_with(
    app: tauri::AppHandle,
    reported_for_command: &Arc<Mutex<std::collections::BTreeSet<String>>>,
    command_id: Option<&str>,
    status: &str,
    legacy_fallback: Option<&'static str>,
) {
    let key = fleet_shield_report_key(command_id, status);
    let Ok(mut reported) = reported_for_command.lock() else {
        return;
    };
    if !reported.insert(key.clone()) {
        return;
    }
    drop(reported);
    let status = status.to_string();
    let command_id = command_id.map(str::to_string);
    let reported_for_command = Arc::clone(reported_for_command);
    tauri::async_runtime::spawn(async move {
        // The dedicated Pro agent owns this queue.  Its handler can persist a
        // lifecycle transition before a transient IPC reply is lost; bounded
        // delivery/retry therefore keeps the worker responsive without
        // claiming a terminal result from the start request alone.
        for attempt in 1..=2 {
            match tokio::time::timeout(
                std::time::Duration::from_secs(15),
                fleet_report_privacy_shield_status(
                    app.clone(),
                    status.clone(),
                    None,
                    command_id.clone(),
                ),
            )
            .await
            {
                Ok(Ok(_)) => return,
                Ok(Err(error))
                    if error.contains("unknown privacy-shield status")
                        && legacy_fallback.is_some() =>
                {
                    // Older Pro sidecars do not know the new bounded codes.
                    // Preserve a terminal generic failure rather than leave
                    // the command permanently applying during a staged update.
                    if matches!(
                        tokio::time::timeout(
                            std::time::Duration::from_secs(15),
                            fleet_report_privacy_shield_status(
                                app.clone(),
                                legacy_fallback.unwrap_or("start_failed").to_string(),
                                None,
                                command_id.clone()
                            ),
                        )
                        .await,
                        Ok(Ok(_))
                    ) {
                        return;
                    }
                }
                Ok(Err(error))
                    if error.contains("unknown privacy-shield status")
                        && status == "session_unavailable" =>
                {
                    // An older Pro with no truthful equivalent (a STOP): leave
                    // the request pending there, exactly as before, and keep
                    // this key so it is not resent on every tick.
                    return;
                }
                Ok(Err(error)) => crate::log_message(
                    "warn",
                    &format!(
                        "[FleetPrivacyShield] status '{}' delivery attempt {} deferred: {}",
                        status, attempt, error
                    ),
                ),
                Err(_) => crate::log_message(
                    "warn",
                    &format!(
                        "[FleetPrivacyShield] status '{}' delivery attempt {} timed out",
                        status, attempt
                    ),
                ),
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        // An IPC outage must not permanently suppress this command's stage.
        // The next supervisor tick may retry; Pro de-duplicates accepted rows.
        if let Ok(mut reported) = reported_for_command.lock() {
            reported.remove(&key);
        }
    });
}

/// Local sessions have no command id, so retain only the current read-back.
/// This permits `stopped → running_local_session → stopped` to reach Fleet
/// while still suppressing the five-second supervisor poll between changes.
fn report_fleet_shield_local_observation(
    app: tauri::AppHandle,
    reported_for_command: &Arc<Mutex<std::collections::BTreeSet<String>>>,
    status: &'static str,
) {
    if let Ok(mut reported) = reported_for_command.lock() {
        reconcile_fleet_shield_local_observation_keys(&mut reported, status);
    }
    report_fleet_shield_once(app, reported_for_command, None, status);
}

fn reconcile_fleet_shield_local_observation_keys(
    reported_for_command: &mut std::collections::BTreeSet<String>,
    status: &str,
) {
    for prior in [
        "running_local_session",
        "running",
        "stopped",
        "windows_camera_policy_denied",
        "app_camera_permission_denied",
        "hardware_unavailable",
        "camera_busy",
        "camera_feed_unavailable",
        "camera_status_unknown",
    ] {
        if prior != status {
            reported_for_command.remove(&fleet_shield_report_key(None, prior));
        }
    }
}

fn fleet_shield_camera_issue(status: &serde_json::Value) -> Option<&'static str> {
    if status
        .get("cameraAvailable")
        .and_then(serde_json::Value::as_bool)
        != Some(false)
    {
        return None;
    }
    match status
        .get("cameraStatus")
        .and_then(serde_json::Value::as_str)
    {
        Some("windows_camera_policy_denied") => Some("windows_camera_policy_denied"),
        Some("app_camera_permission_denied") => Some("app_camera_permission_denied"),
        Some("hardware_unavailable") => Some("hardware_unavailable"),
        Some("camera_busy") => Some("camera_busy"),
        Some("camera_feed_unavailable") => Some("camera_feed_unavailable"),
        _ => Some("camera_status_unknown"),
    }
}

// Forward only closed diagnostic codes, never local messages or logs.
fn fleet_shield_start_failure(
    started: &serde_json::Value,
    status: &serde_json::Value,
) -> &'static str {
    match started
        .get("diagnosticCode")
        .and_then(serde_json::Value::as_str)
    {
        Some("runtime_unavailable" | "runtime_dependency_missing") => "runtime_dependency_missing",
        Some("model_download_failed") => "model_download_failed",
        Some("model_invalid") => "model_invalid",
        Some("camera_busy") => "camera_busy",
        Some("camera_feed_unavailable") => "camera_feed_unavailable",
        Some("hardware_unavailable") => "hardware_unavailable",
        Some("windows_camera_policy_denied") => "windows_camera_policy_denied",
        Some("app_camera_permission_denied") => "app_camera_permission_denied",
        _ => fleet_shield_camera_issue(status).unwrap_or("start_failed"),
    }
}

fn fleet_shield_start_params(
    state: &crate::settings::FleetShieldDesiredState,
    shield: &crate::settings::PrivacyShieldSettings,
) -> Result<HashMap<String, String>, String> {
    if shield
        .look_away_delay_seconds
        .is_some_and(|value| value > 300)
    {
        return Err("Fleet supplied an invalid look-away delay".to_string());
    }
    let blur_enabled = match state.mode.as_str() {
        "notify_only" => false,
        "blur_notify" => true,
        _ => return Err("Fleet supplied an unsupported Privacy Shield mode".to_string()),
    };
    let mut params = HashMap::from([
        ("Camera".to_string(), "0".to_string()),
        ("Mode".to_string(), state.mode.clone()),
        // Fleet observes all three classes.  The signed mode below controls
        // display blur only; Notify-only must never silently become blur.
        (
            "CheckGaze".to_string(),
            shield
                .look_away_detection_enabled
                .unwrap_or(true)
                .to_string(),
        ),
        ("CheckFaces".to_string(), "true".to_string()),
        ("CheckPhone".to_string(), "true".to_string()),
        ("CaptureOnDevice".to_string(), "false".to_string()),
        ("CaptureOnMultiFace".to_string(), "false".to_string()),
        ("FleetVideoOnly".to_string(), "true".to_string()),
        (
            "ModelLevel".to_string(),
            shield
                .model_size
                .clone()
                .unwrap_or_else(|| "medium".to_string()),
        ),
        (
            "Confidence".to_string(),
            shield.confidence_threshold.unwrap_or(0.5).to_string(),
        ),
        (
            "OverlayOpacity".to_string(),
            (shield.blur_opacity.unwrap_or(200.0) as u32).to_string(),
        ),
        (
            "WakeDelayMs".to_string(),
            shield.wake_delay_seconds.unwrap_or(150).to_string(),
        ),
        (
            "LookAwayDelaySeconds".to_string(),
            shield.look_away_delay_seconds.unwrap_or(10).to_string(),
        ),
        (
            "DeviceWakeMultiplier".to_string(),
            shield.device_wake_multiplier.unwrap_or(5.0).to_string(),
        ),
        (
            "MultiFaceWakeMultiplier".to_string(),
            shield.multi_face_wake_multiplier.unwrap_or(5.0).to_string(),
        ),
        (
            "BufferFrames".to_string(),
            shield.detection_buffer_frames.unwrap_or(2).to_string(),
        ),
        (
            "CaptureSpeed".to_string(),
            shield.capture_speed.unwrap_or(1).to_string(),
        ),
    ]);
    params.insert(
        "BlurGaze".to_string(),
        (blur_enabled && shield.gaze_detection_enabled.unwrap_or(true)).to_string(),
    );
    params.insert(
        "BlurFaces".to_string(),
        (blur_enabled && shield.anti_peeping_enabled.unwrap_or(true)).to_string(),
    );
    params.insert(
        "BlurPhone".to_string(),
        (blur_enabled && shield.camera_hunter_enabled.unwrap_or(true)).to_string(),
    );
    Ok(params)
}

fn local_shield_restart_params(
    mode: &str,
    camera_index: u32,
    observed: &ShieldNativeOptions,
    shield: &crate::settings::PrivacyShieldSettings,
    local_delay: Option<u32>,
    fleet_delay: Option<u32>,
) -> Result<HashMap<String, String>, String> {
    if !matches!(mode, "notify_only" | "blur_notify")
        || camera_index > 32
        || !observed.is_bounded()
        || fleet_delay.unwrap_or_else(|| local_delay.unwrap_or(0)) > 300
    {
        return Err("pre-pause local Shield options are unavailable".into());
    }
    let blur = mode == "blur_notify";
    Ok(HashMap::from([
        ("Camera".into(), camera_index.to_string()),
        ("Mode".into(), mode.into()),
        (
            "CheckGaze".into(),
            fleet_delay
                .map_or(observed.check_gaze, |_| {
                    shield.look_away_detection_enabled.unwrap_or(true)
                })
                .to_string(),
        ),
        ("CheckFaces".into(), observed.check_faces.to_string()),
        ("CheckPhone".into(), observed.check_phone.to_string()),
        (
            "CaptureOnDevice".into(),
            if fleet_delay.is_none() && observed.fleet_video_only == Some(true) {
                shield.capture_on_device.unwrap_or(false)
            } else {
                observed.capture_on_device
            }
            .to_string(),
        ),
        (
            "CaptureOnMultiFace".into(),
            if fleet_delay.is_none() && observed.fleet_video_only == Some(true) {
                shield.capture_on_multi_face.unwrap_or(false)
            } else {
                observed.capture_on_multi_face
            }
            .to_string(),
        ),
        (
            "BlurGaze".into(),
            (blur && shield.gaze_detection_enabled.unwrap_or(observed.blur_gaze)).to_string(),
        ),
        (
            "BlurFaces".into(),
            (blur && shield.anti_peeping_enabled.unwrap_or(observed.blur_faces)).to_string(),
        ),
        (
            "BlurPhone".into(),
            (blur && shield.camera_hunter_enabled.unwrap_or(observed.blur_phone)).to_string(),
        ),
        (
            "ModelLevel".into(),
            shield
                .model_size
                .clone()
                .unwrap_or_else(|| observed.model_level.clone()),
        ),
        (
            "Confidence".into(),
            shield
                .confidence_threshold
                .map(f64::from)
                .unwrap_or(observed.confidence)
                .to_string(),
        ),
        (
            "OverlayOpacity".into(),
            (shield
                .blur_opacity
                .map(|v| v as u32)
                .unwrap_or(observed.overlay_opacity))
            .to_string(),
        ),
        (
            "WakeDelayMs".into(),
            shield
                .wake_delay_seconds
                .unwrap_or(observed.wake_delay_ms)
                .to_string(),
        ),
        (
            "LookAwayDelaySeconds".into(),
            fleet_delay
                .unwrap_or_else(|| local_delay.unwrap_or(0))
                .to_string(),
        ),
        (
            "DeviceWakeMultiplier".into(),
            shield
                .device_wake_multiplier
                .map(f64::from)
                .unwrap_or(observed.device_wake_multiplier)
                .to_string(),
        ),
        (
            "MultiFaceWakeMultiplier".into(),
            shield
                .multi_face_wake_multiplier
                .map(f64::from)
                .unwrap_or(observed.multi_face_wake_multiplier)
                .to_string(),
        ),
        (
            "BufferFrames".into(),
            shield
                .detection_buffer_frames
                .unwrap_or(observed.buffer_frames)
                .to_string(),
        ),
        (
            "CaptureSpeed".into(),
            shield
                .capture_speed
                .unwrap_or(observed.capture_speed)
                .to_string(),
        ),
    ]))
}

async fn local_shield_intent_still_current(
    transaction: &crate::settings::ShieldPolicyTransaction,
) -> Result<bool, String> {
    let state = parse_fleet_shield_state(fleet_sync_authoritative_shield_state().await?)?;
    let settings = crate::settings::read_settings()?;
    Ok(state
        .as_ref()
        .map_or(transaction.shield_revision == 0, |state| {
            state.revision == transaction.shield_revision
                && !state.enabled
                && state.command_id.is_none()
        })
        && !settings
            .app
            .fleet
            .privacy_shield_policy_transaction
            .as_ref()
            .is_some_and(|tx| tx.local_stop_requested)
        && settings.policy.master_config_version == Some(transaction.epoch_version)
        && fleet_shield_tuning_hash(&settings.ideal.privacy.privacy_shield)
            == transaction.expected_hash)
}

fn fleet_shield_requires_reconfiguration(
    applied_revision: Option<i64>,
    applied_command_id: Option<&str>,
    state: &crate::settings::FleetShieldDesiredState,
) -> bool {
    if applied_revision != Some(state.revision) {
        return true;
    }
    // A reset/re-enrolment checkpoint may replay a revision number. Only an
    // organization default without a command id can rely on revision alone.
    state
        .command_id
        .as_deref()
        .is_some_and(|command_id| applied_command_id != Some(command_id))
}

fn fleet_shield_tuning_hash(shield: &crate::settings::PrivacyShieldSettings) -> String {
    use sha2::{Digest, Sha256};
    let tuning = serde_json::json!({
        "gaze": shield.gaze_detection_enabled,
        "look_away_detection_enabled": shield.look_away_detection_enabled,
        "look_away_delay_seconds": shield.look_away_delay_seconds,
        "faces": shield.anti_peeping_enabled,
        "phone": shield.camera_hunter_enabled,
        "confidence": shield.confidence_threshold,
        "wake": shield.wake_delay_seconds,
        "opacity": shield.blur_opacity,
        "model": shield.model_size,
        "buffer": shield.detection_buffer_frames,
        "device_multiplier": shield.device_wake_multiplier,
        "face_multiplier": shield.multi_face_wake_multiplier,
        "capture_speed": shield.capture_speed,
        "fleet_capture_on_phone": shield.fleet_capture_on_phone,
        "fleet_capture_on_multi_face": shield.fleet_capture_on_multi_face,
        "notify_look_away": shield.look_away_notifications_enabled,
        "notify_multiple_faces": shield.multiple_faces_notifications_enabled,
        "notify_phone": shield.phone_notifications_enabled,
        "fleet_notification_limit": shield.fleet_notification_limit,
        "fleet_notification_window": shield.fleet_notification_window_seconds,
    });
    hex::encode(Sha256::digest(tuning.to_string().as_bytes()))
}

async fn fleet_shield_intent_still_current(
    expected: &crate::settings::FleetShieldDesiredState,
    expected_epoch: Option<u32>,
    expected_hash: &str,
) -> Result<bool, String> {
    let latest = fleet_sync_authoritative_shield_state().await?;
    let latest = serde_json::from_value::<crate::settings::FleetShieldDesiredState>(latest).ok();
    let settings = crate::settings::read_settings()?;
    Ok(fleet_shield_intent_matches(
        expected,
        latest.as_ref(),
        expected_epoch,
        settings.policy.master_config_version,
        expected_hash,
        &fleet_shield_tuning_hash(&settings.ideal.privacy.privacy_shield),
    ))
}

fn fleet_shield_intent_matches(
    expected: &crate::settings::FleetShieldDesiredState,
    latest: Option<&crate::settings::FleetShieldDesiredState>,
    expected_epoch: Option<u32>,
    latest_epoch: Option<u32>,
    expected_hash: &str,
    latest_hash: &str,
) -> bool {
    latest == Some(expected) && latest_epoch == expected_epoch && latest_hash == expected_hash
}

#[derive(Debug, PartialEq, Eq)]
enum ShieldQuotaAction {
    Continue,
    Block,
    PreserveUnowned,
    StopOwned,
}

fn shield_quota_action(exhausted: bool, running: bool, fleet_owned: bool) -> ShieldQuotaAction {
    if !exhausted {
        ShieldQuotaAction::Continue
    } else if !running {
        ShieldQuotaAction::Block
    } else if fleet_owned {
        ShieldQuotaAction::StopOwned
    } else {
        ShieldQuotaAction::PreserveUnowned
    }
}

fn fleet_shield_requires_takeover(enabled: bool, running: bool, fleet_owned: bool) -> bool {
    enabled && running && !fleet_owned
}

fn fleet_shield_should_apply_stop(
    running: bool,
    state: &crate::settings::FleetShieldDesiredState,
    fleet_owns_session: bool,
    needs_reconfiguration: bool,
) -> bool {
    running
        && !state.enabled
        && needs_reconfiguration
        && (state.command_id.is_some() || fleet_owns_session)
}

async fn privacy_shield_status(app: &tauri::AppHandle) -> Result<serde_json::Value, String> {
    let result = crate::backend::run_backend_script_unlocked(
        app.clone(),
        "Get-PrivacyShieldStatus".to_string(),
        HashMap::new(),
    )
    .await;
    publish_shield_launch_observation(result.as_ref().ok());
    result
}

fn publish_shield_launch_observation(status: Option<&serde_json::Value>) {
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    static LAST: std::sync::OnceLock<std::sync::Mutex<Option<(Instant, String)>>> =
        std::sync::OnceLock::new();
    let origin = status.and_then(crate::backend::shield_launch_origin);
    let identity = status
        .map(|value| {
            format!(
                "{}:{}:{:?}",
                value["processId"], value["processStartTicks"], origin
            )
        })
        .unwrap_or_default();
    let Ok(mut last) = LAST.get_or_init(|| std::sync::Mutex::new(None)).lock() else {
        return;
    };
    if last
        .as_ref()
        .is_some_and(|(at, prior)| prior == &identity && at.elapsed() < Duration::from_secs(15))
    {
        return;
    }
    let Ok(elapsed) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return;
    };
    let Ok(sampled_ms) = u64::try_from(elapsed.as_millis()) else {
        return;
    };
    *last = Some((Instant::now(), identity));
    drop(last);
    tauri::async_runtime::spawn(async move {
        let _ = crate::sidecar::dispatch_paid_command(
            "fleet_agent_privacy_shield_origin",
            serde_json::json!({
                "origin": origin, "sampledAtMs": sampled_ms,
            }),
        )
        .await;
    });
}

fn fleet_shield_running_state(status: &serde_json::Value) -> Result<bool, String> {
    if status.get("error").and_then(serde_json::Value::as_bool) == Some(true) {
        return Err("Privacy Shield native status is unavailable".to_string());
    }
    status
        .get("running")
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| "Privacy Shield native running state is unknown".to_string())
}

/// Each refresh token came from a verified, device-scoped Pro command. Sample
/// the native detector after receiving it, then return only closed state and
/// the locally stored signed policy epoch. An old Pro cache cannot manufacture this sample.
async fn report_pending_shield_refresh_observations(app: &tauri::AppHandle) -> Result<(), String> {
    let response = crate::sidecar::dispatch_paid_command(
        "fleet_agent_shield_refresh_requests",
        serde_json::Value::Null,
    )
    .await?;
    let Some(requests) = response
        .get("requests")
        .and_then(serde_json::Value::as_array)
    else {
        return Err("Shield refresh request response is malformed".into());
    };
    if requests.is_empty() {
        return Ok(());
    }
    let eligible: Vec<_> = requests
        .iter()
        .filter_map(|request| {
            let command_id = request.get("commandId")?.as_str()?;
            let epoch_version = request.get("epochVersion")?.as_i64()?;
            (uuid::Uuid::parse_str(command_id).is_ok() && epoch_version >= 0)
                .then(|| (command_id.to_string(), epoch_version))
        })
        .collect();
    if eligible.is_empty() {
        return Ok(());
    }
    let sample = sample_shield_refresh_observation_locked(app).await?;
    for (command_id, epoch_version) in eligible {
        crate::sidecar::dispatch_paid_command(
            "fleet_agent_shield_refresh_observation",
            serde_json::json!({
                "commandId": command_id,
                "epochVersion": epoch_version,
                "storedEpoch": sample.stored_epoch,
                "sampledAt": sample.sampled_at.clone(),
                "running": sample.running,
                "mode": sample.mode.clone(),
                "nativeOptions": sample.native_options.clone(),
                "storedSettings": sample.stored_settings.clone(),
            }),
        )
        .await?;
    }
    Ok(())
}

#[derive(Clone)]
struct ShieldRefreshSample {
    stored_epoch: i64,
    sampled_at: String,
    running: bool,
    mode: Option<String>,
    native_options: Option<ShieldNativeOptions>,
    stored_settings: ShieldStoredSettings,
}

async fn sample_shield_refresh_observation_locked(
    app: &tauri::AppHandle,
) -> Result<ShieldRefreshSample, String> {
    let runtime = tokio::runtime::Handle::current();
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let _guard = acquire_tick_shield_lock()?;
        runtime.block_on(sample_shield_refresh_observation(&app))
    })
    .await
    .map_err(|error| format!("Shield inspection worker failed: {error}"))?
}

async fn sample_shield_refresh_observation(
    app: &tauri::AppHandle,
) -> Result<ShieldRefreshSample, String> {
    require_single_interactive_shield_session()?;
    let settings = crate::settings::read_settings()?;
    if settings
        .app
        .fleet
        .privacy_shield_policy_transaction
        .as_ref()
        .is_some_and(|tx| tx.last_stage != Some(ShieldPolicyProgressStage::Failed))
    {
        return Err("Shield policy is transitioning; inspection will retry".into());
    }
    let native = privacy_shield_status(app).await?;
    let running = fleet_shield_running_state(&native)?;
    let mode = fleet_shield_reported_mode(&native);
    if running && mode.is_none() {
        return Err("native Shield running mode is unknown".into());
    }
    Ok(ShieldRefreshSample {
        stored_epoch: i64::from(settings.policy.master_config_version.unwrap_or(0)),
        sampled_at: chrono::Utc::now().to_rfc3339(),
        running,
        mode,
        native_options: fleet_shield_native_options(&native, running),
        stored_settings: fleet_shield_stored_settings(&settings.ideal.privacy.privacy_shield),
    })
}

/// Extract only the detector's closed, process-derived mode vocabulary. The
/// bridge never forwards a raw command line, camera name, PID, frame, or log.
fn fleet_shield_reported_mode(status: &serde_json::Value) -> Option<String> {
    match status.get("activeMode").and_then(serde_json::Value::as_str) {
        Some("notify_only") => Some("notify_only".to_string()),
        Some("blur_notify") => Some("blur_notify".to_string()),
        _ => None,
    }
}

fn fleet_shield_native_options(
    status: &serde_json::Value,
    running: bool,
) -> Option<ShieldNativeOptions> {
    if !running {
        return None;
    }
    status
        .get("nativeOptions")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .filter(ShieldNativeOptions::is_bounded)
}

fn fleet_shield_launch_matches(
    status: &serde_json::Value,
    state: &crate::settings::FleetShieldDesiredState,
    params: &HashMap<String, String>,
) -> bool {
    if status
        .get("cameraIndex")
        .and_then(serde_json::Value::as_u64)
        != params
            .get("Camera")
            .and_then(|value| value.parse::<u64>().ok())
    {
        return false;
    }
    if fleet_shield_reported_mode(status).as_deref() != Some(state.mode.as_str()) {
        return false;
    }
    let fleet_capture_requested = params.get("FleetVideoOnly").is_some_and(|v| v == "true")
        && ["CaptureOnDevice", "CaptureOnMultiFace"]
            .iter()
            .any(|key| params.get(*key).is_some_and(|v| v == "true"));
    if fleet_capture_requested
        && status
            .pointer("/nativeOptions/fleetVideoOnly")
            .and_then(Value::as_bool)
            != Some(true)
    {
        return false;
    }
    let Some(observed) = fleet_shield_native_options(status, true) else {
        return false;
    };
    let expected = serde_json::json!({
        "checkGaze": params.get("CheckGaze") == Some(&"true".to_string()),
        "checkFaces": params.get("CheckFaces") == Some(&"true".to_string()),
        "checkPhone": params.get("CheckPhone") == Some(&"true".to_string()),
        "blurGaze": params.get("BlurGaze") == Some(&"true".to_string()),
        "blurFaces": params.get("BlurFaces") == Some(&"true".to_string()),
        "blurPhone": params.get("BlurPhone") == Some(&"true".to_string()),
        "captureOnDevice": params.get("CaptureOnDevice") == Some(&"true".to_string()),
        "captureOnMultiFace": params.get("CaptureOnMultiFace") == Some(&"true".to_string()),
        "fleetVideoOnly": if params.get("FleetVideoOnly").is_some_and(|v| v == "true") { Some(true) } else { None },
        "modelLevel": params.get("ModelLevel"),
        "confidence": params.get("Confidence").and_then(|v| v.parse::<f64>().ok()),
        "overlayOpacity": params.get("OverlayOpacity").and_then(|v| v.parse::<u32>().ok()),
        "wakeDelayMs": params.get("WakeDelayMs").and_then(|v| v.parse::<u32>().ok()),
        "lookAwayDelaySeconds": params.get("LookAwayDelaySeconds").and_then(|v| v.parse::<u32>().ok()),
        "deviceWakeMultiplier": params.get("DeviceWakeMultiplier").and_then(|v| v.parse::<f64>().ok()),
        "multiFaceWakeMultiplier": params.get("MultiFaceWakeMultiplier").and_then(|v| v.parse::<f64>().ok()),
        "bufferFrames": params.get("BufferFrames").and_then(|v| v.parse::<u32>().ok()),
        "captureSpeed": params.get("CaptureSpeed").and_then(|v| v.parse::<u32>().ok()),
    });
    serde_json::from_value::<ShieldNativeOptions>(expected)
        .ok()
        .as_ref()
        == Some(&observed)
}

fn fleet_shield_stored_settings(
    shield: &crate::settings::PrivacyShieldSettings,
) -> ShieldStoredSettings {
    ShieldStoredSettings {
        look_away_delay_seconds: shield.look_away_delay_seconds.filter(|value| *value <= 300),
        wake_delay_seconds: shield
            .wake_delay_seconds
            .filter(|value| (50..=1_500).contains(value)),
        device_wake_multiplier: shield
            .device_wake_multiplier
            .map(f64::from)
            .filter(|value| value.is_finite() && (1.0..=20.0).contains(value)),
        multi_face_wake_multiplier: shield
            .multi_face_wake_multiplier
            .map(f64::from)
            .filter(|value| value.is_finite() && (1.0..=20.0).contains(value)),
        detection_buffer_frames: shield
            .detection_buffer_frames
            .filter(|value| (1..=8).contains(value)),
        gaze_detection_enabled: shield.gaze_detection_enabled,
        anti_peeping_enabled: shield.anti_peeping_enabled,
        camera_hunter_enabled: shield.camera_hunter_enabled,
        look_away_notifications_enabled: shield.look_away_notifications_enabled,
        multiple_faces_notifications_enabled: shield.multiple_faces_notifications_enabled,
        phone_notifications_enabled: shield.phone_notifications_enabled,
        fleet_notification_limit: shield
            .fleet_notification_limit
            .filter(|value| *value <= 1_000),
        fleet_notification_window_seconds: shield
            .fleet_notification_window_seconds
            .filter(|value| (1..=86_400).contains(value)),
    }
}

async fn apply_fleet_privacy_shield_policy(
    app: &tauri::AppHandle,
    reported_for_command: &Arc<Mutex<std::collections::BTreeSet<String>>>,
) -> Result<(), String> {
    require_single_interactive_shield_session()?;
    let fleet_policy_active = match verify_service_shield_profile().await {
        Ok(active) => active,
        Err(error) if error == "protected Fleet Shield configuration is unavailable" => {
            return observe_detargeted_stop(app, reported_for_command).await
        }
        Err(error) => return Err(error),
    };
    if let Some(transaction) = crate::settings::read_settings()?
        .app
        .fleet
        .privacy_shield_policy_transaction
    {
        return resume_shield_policy_transaction(
            app,
            reported_for_command,
            transaction,
            fleet_policy_active,
        )
        .await;
    }
    let state = fleet_sync_authoritative_shield_state().await?;
    let Some(state) =
        serde_json::from_value::<crate::settings::FleetShieldDesiredState>(state).ok()
    else {
        // No Fleet Shield desired state does not mean the detector is stopped:
        // an employee can have started it locally. Publish one fresh, bounded
        // read-back so Fleet distinguishes a local session from a disconnected
        // agent or a Fleet-managed session.
        let local = privacy_shield_status(app).await?;
        let status = if fleet_shield_running_state(&local)? {
            "running" // Existing process has no verified launch origin.
        } else {
            fleet_shield_camera_issue(&local).unwrap_or("stopped")
        };
        report_fleet_shield_local_observation(app.clone(), reported_for_command, status);
        return Ok(());
    };
    let command_id = state.command_id.as_deref();
    report_fleet_shield_once(app.clone(), reported_for_command, command_id, "received");

    let before = privacy_shield_status(app).await?;
    let running = fleet_shield_running_state(&before)?;
    let settings = crate::settings::read_settings()?;
    if !running
        && state.enabled
        && settings
            .app
            .fleet
            .privacy_shield_stopped_policy_hold
            .as_ref()
            .is_some_and(|hold| {
                hold.shield_revision == state.revision
                    && hold.command_id.as_deref() == state.command_id.as_deref()
            })
    {
        // Saving policy while stopped must not manufacture a Start. A newer
        // desired-state request changes revision/command and releases hold.
        report_fleet_shield_local_observation(app.clone(), reported_for_command, "stopped");
        return Ok(());
    }
    let tuning_hash = fleet_shield_tuning_hash(&settings.ideal.privacy.privacy_shield);
    let policy_epoch = settings.policy.master_config_version;
    let needs_reconfiguration = fleet_shield_requires_reconfiguration(
        settings.app.fleet.privacy_shield_applied_revision,
        settings
            .app
            .fleet
            .privacy_shield_applied_command_id
            .as_deref(),
        &state,
    ) || fleet_shield_requires_takeover(
        state.enabled,
        running,
        settings.app.fleet.privacy_shield_session_owned,
    ) || (state.enabled
        && running
        && settings
            .app
            .fleet
            .privacy_shield_applied_tuning_hash
            .as_deref()
            != Some(tuning_hash.as_str()));

    if !state.enabled {
        let should_stop = fleet_shield_should_apply_stop(
            running,
            &state,
            settings.app.fleet.privacy_shield_session_owned,
            needs_reconfiguration,
        );
        if !needs_reconfiguration {
            // Fleet's Off state is an instruction to stop the current session,
            // not a permanent local lock. Once this exact revision/command
            // has been applied, observe later local starts instead of stopping
            // them again on every supervisor tick.
            if settings.app.fleet.privacy_shield_session_owned {
                crate::settings::patch_settings(serde_json::json!({
                    "app": { "fleet": { "privacyShieldSessionOwned": false } }
                }))?;
            }
            crate::set_tray_shield_running(app, running);
            report_fleet_shield_local_observation(
                app.clone(),
                reported_for_command,
                if running {
                    "running" // A cached ownership flag is not launch provenance.
                } else {
                    fleet_shield_camera_issue(&before).unwrap_or("stopped")
                },
            );
            return Ok(());
        }
        if should_stop {
            report_fleet_shield_once(app.clone(), reported_for_command, command_id, "applying");
            let stopped = crate::backend::run_backend_script_unlocked(
                app.clone(),
                "Stop-PrivacyShield".to_string(),
                HashMap::new(),
            )
            .await?;
            if stopped.get("success").and_then(serde_json::Value::as_bool) != Some(true) {
                return Err("Privacy Shield stop was not accepted by the device".to_string());
            }
            let read_back = privacy_shield_status(app).await?;
            if fleet_shield_running_state(&read_back)? {
                return Err("Privacy Shield is still running after the stop request".to_string());
            }
        }
        if !fleet_shield_intent_still_current(&state, policy_epoch, &tuning_hash).await? {
            return Ok(());
        }
        crate::settings::patch_settings(serde_json::json!({
            "app": { "fleet": {
                "privacyShieldSessionOwned": false,
                "privacyShieldAppliedRevision": state.revision,
                "privacyShieldAppliedCommandId": state.command_id.clone(),
                "privacyShieldAppliedTuningHash": tuning_hash,
            } }
        }))?;
        crate::set_tray_shield_running(app, running && !should_stop);
        if command_id.is_some() {
            report_fleet_shield_once(
                app.clone(),
                reported_for_command,
                command_id,
                "disabled_by_policy",
            );
        } else {
            report_fleet_shield_local_observation(
                app.clone(),
                reported_for_command,
                if running && !should_stop {
                    "running" // Existing process origin was not established.
                } else {
                    "stopped"
                },
            );
        }
        return Ok(());
    }

    // Quota is charged by the existing minute task. Never restart while
    // exhausted; if Fleet owns a running process, stop it under this lock.
    let quota_action = shield_quota_action(
        crate::shield_quota::is_quota_exhausted(),
        running,
        settings.app.fleet.privacy_shield_session_owned,
    );
    if quota_action != ShieldQuotaAction::Continue {
        if quota_action == ShieldQuotaAction::PreserveUnowned {
            // Do not assert the local detector has stopped; the command has
            // not taken ownership and cannot safely apply an exhausted Start.
            report_fleet_shield_local_observation(app.clone(), reported_for_command, "running");
            return Err("Privacy Shield takeover is blocked by the daily quota".into());
        }
        if quota_action == ShieldQuotaAction::StopOwned {
            let stopped = crate::backend::run_backend_script_unlocked(
                app.clone(),
                "Stop-PrivacyShield".to_string(),
                HashMap::new(),
            )
            .await?;
            if stopped.get("success").and_then(serde_json::Value::as_bool) != Some(true)
                || fleet_shield_running_state(&privacy_shield_status(app).await?)?
            {
                return Err("Privacy Shield quota stop was not observed".to_string());
            }
            crate::settings::patch_settings(serde_json::json!({
                "app": { "fleet": { "privacyShieldSessionOwned": false } }
            }))?;
            crate::set_tray_shield_running(app, false);
        }
        report_fleet_shield_once(
            app.clone(),
            reported_for_command,
            command_id,
            "quota_exhausted",
        );
        return Ok(());
    }

    if let Some(issue) = fleet_shield_camera_issue(&before) {
        report_fleet_shield_once(app.clone(), reported_for_command, command_id, issue);
        return Ok(());
    }
    if running && !needs_reconfiguration {
        if !fleet_shield_intent_still_current(&state, policy_epoch, &tuning_hash).await? {
            return Ok(());
        }
        crate::settings::patch_settings(serde_json::json!({
            "app": { "fleet": { "privacyShieldSessionOwned": true } }
        }))?;
        crate::set_tray_shield_running(app, true);
        let mut params = fleet_shield_start_params(&state, &settings.ideal.privacy.privacy_shield)?;
        params.insert(
            "LookAwayDelaySeconds".into(),
            fleet_policy_active
                .map_or(10, |policy| policy.0)
                .to_string(),
        );
        params.insert(
            "CheckGaze".into(),
            fleet_policy_active
                .is_none_or(|policy| policy.1)
                .to_string(),
        );
        if let Some(policy) = fleet_policy_active {
            params.insert("CaptureOnDevice".into(), policy.2.to_string());
            params.insert("CaptureOnMultiFace".into(), policy.3.to_string());
            params.insert("FleetVideoOnly".into(), "true".into());
        }
        report_fleet_shield_once(
            app.clone(),
            reported_for_command,
            command_id,
            if fleet_shield_launch_matches(&before, &state, &params) {
                "running_fleet_session"
            } else {
                "applying"
            },
        );
        return Ok(());
    }

    report_fleet_shield_once(app.clone(), reported_for_command, command_id, "applying");
    if running {
        // A mode is encoded in the long-lived detector launch flags.  A
        // fresh Fleet revision therefore reconfigures a running session by
        // stopping it, verifying that stop, then launching it with the new
        // signed mode.  Never claim the new mode from a running bit alone.
        let stopped = crate::backend::run_backend_script_unlocked(
            app.clone(),
            "Stop-PrivacyShield".to_string(),
            HashMap::new(),
        )
        .await?;
        if stopped.get("success").and_then(serde_json::Value::as_bool) != Some(true) {
            return Err(
                "Privacy Shield mode reconfiguration was not accepted by the device".to_string(),
            );
        }
        let stopped_read_back = privacy_shield_status(app).await?;
        if fleet_shield_running_state(&stopped_read_back)? {
            return Err(
                "Privacy Shield is still running before Fleet mode reconfiguration".to_string(),
            );
        }
    }
    // Policy and Start/Stop commands arrive independently. A newer Stop or
    // signed epoch received while we awaited the stop must win before launch.
    if !fleet_shield_intent_still_current(&state, policy_epoch, &tuning_hash).await? {
        return Ok(());
    }
    let mut params = fleet_shield_start_params(&state, &settings.ideal.privacy.privacy_shield)?;
    params.insert(
        "LookAwayDelaySeconds".into(),
        fleet_policy_active
            .map_or(10, |policy| policy.0)
            .to_string(),
    );
    params.insert(
        "CheckGaze".into(),
        fleet_policy_active
            .is_none_or(|policy| policy.1)
            .to_string(),
    );
    if let Some(policy) = fleet_policy_active {
        params.insert("CaptureOnDevice".into(), policy.2.to_string());
        params.insert("CaptureOnMultiFace".into(), policy.3.to_string());
        params.insert("FleetVideoOnly".into(), "true".into());
    }
    let started = crate::backend::run_backend_script_unlocked(
        app.clone(),
        "Start-PrivacyShield".to_string(),
        params.clone(),
    )
    .await?;
    if started.get("success").and_then(serde_json::Value::as_bool) != Some(true) {
        let read_back = privacy_shield_status(app).await.unwrap_or(before);
        let issue = fleet_shield_start_failure(&started, &read_back);
        report_fleet_shield_once(app.clone(), reported_for_command, command_id, issue);
        return Ok(());
    }
    let read_back = privacy_shield_status(app).await?;
    if !fleet_shield_running_state(&read_back)? {
        return Err("Privacy Shield start has not reached a running read-back yet".to_string());
    }
    let still_current = fleet_shield_intent_still_current(&state, policy_epoch, &tuning_hash).await;
    if !matches!(still_current, Ok(true)) {
        // A Stop can arrive while the launcher is in flight. Do not publish
        // the old Start as applied, and leave no stale Fleet-started session.
        // An unavailable Pro read is unknown, so it also fails closed here.
        let stopped = crate::backend::run_backend_script_unlocked(
            app.clone(),
            "Stop-PrivacyShield".to_string(),
            HashMap::new(),
        )
        .await?;
        if stopped.get("success").and_then(serde_json::Value::as_bool) != Some(true)
            || fleet_shield_running_state(&privacy_shield_status(app).await?)?
        {
            return Err("Privacy Shield could not stop after a newer Fleet request".to_string());
        }
        return still_current.map(|_| ());
    }
    crate::settings::patch_settings(serde_json::json!({
        "app": { "fleet": {
            "privacyShieldSessionOwned": true,
            "privacyShieldAppliedRevision": state.revision,
            "privacyShieldAppliedCommandId": state.command_id.clone(),
            "privacyShieldAppliedTuningHash": tuning_hash,
        } }
    }))?;
    crate::set_tray_shield_running(app, true);
    report_fleet_shield_once(
        app.clone(),
        reported_for_command,
        command_id,
        if fleet_shield_launch_matches(&read_back, &state, &params) {
            "running_fleet_session"
        } else {
            "applying"
        },
    );
    Ok(())
}

async fn observe_detargeted_stop(
    app: &tauri::AppHandle,
    reported_for_command: &Arc<Mutex<std::collections::BTreeSet<String>>>,
) -> Result<(), String> {
    let (state, stopped) = check_detargeted_stop_with(
        || async {
            parse_fleet_shield_state(fleet_sync_authoritative_shield_state_with(None, true).await?)?
                .ok_or("protected signed Stop is unavailable".to_string())
        },
        || async { fleet_shield_running_state(&privacy_shield_status(app).await?) },
    )
    .await?;
    let command_id = state
        .command_id
        .as_deref()
        .ok_or("protected signed Stop command is unavailable")?;
    report_fleet_shield_once(
        app.clone(),
        reported_for_command,
        Some(command_id),
        "received",
    );
    if !stopped {
        report_fleet_shield_once(
            app.clone(),
            reported_for_command,
            Some(command_id),
            "stop_waiting_ownership",
        );
        return Err(
            "Shield Stop is waiting because the running detector's ownership is unverified".into(),
        );
    }
    report_fleet_shield_once(
        app.clone(),
        reported_for_command,
        Some(command_id),
        "disabled_by_policy",
    );
    Ok(())
}

async fn check_detargeted_stop_with<R, RFut, S, SFut>(
    mut read_state: R,
    mut read_running: S,
) -> Result<(crate::settings::FleetShieldDesiredState, bool), String>
where
    R: FnMut() -> RFut,
    RFut: std::future::Future<Output = Result<crate::settings::FleetShieldDesiredState, String>>,
    S: FnMut() -> SFut,
    SFut: std::future::Future<Output = Result<bool, String>>,
{
    let state = read_state().await?;
    if read_running().await? {
        if read_state().await? != state {
            return Err("Shield Stop changed before waiting status could be recorded".into());
        }
        return Ok((state, false));
    }
    if read_state().await? != state || read_running().await? {
        return Err("Shield Stop could not be confirmed after the policy changed".into());
    }
    Ok((state, true))
}

async fn resume_shield_policy_transaction(
    app: &tauri::AppHandle,
    reported_for_command: &Arc<Mutex<std::collections::BTreeSet<String>>>,
    mut transaction: crate::settings::ShieldPolicyTransaction,
    fleet_policy_active: Option<(u32, bool, bool, bool)>,
) -> Result<(), String> {
    let prior_failed = transaction.last_stage == Some(ShieldPolicyProgressStage::Failed);
    if prior_failed && !shield_retry_is_due(&transaction) && !transaction.local_stop_requested {
        return Err("Shield policy retry is deferred after failure".into());
    }
    let settings = crate::settings::read_settings()?;
    let native = privacy_shield_status(app).await?;
    let running = fleet_shield_running_state(&native)?;
    if transaction.local_stop_requested {
        require_no_unverified_recovery_detector(running)?;
        let state = parse_fleet_shield_state(fleet_sync_authoritative_shield_state().await?)?;
        if !prior_failed {
            advance_shield_policy_progress(
                &mut transaction,
                ShieldPolicyProgressStage::Failed,
                Some(ShieldPolicyProgressReason::IntentSuperseded),
            )
            .await?;
        }
        crate::settings::patch_settings(serde_json::json!({ "app": { "fleet": {
            "privacyShieldStoppedPolicyHold": {
                "epochVersion": settings.policy.master_config_version.unwrap_or(0),
                "shieldRevision": state.as_ref().map_or(0, |state| state.revision),
                "commandId": state.as_ref().and_then(|state| state.command_id.clone()),
            }
        }}}))?;
        store_shield_policy_transaction(None)?;
        return Ok(());
    }
    if shield_recovery_checkpoint(
        transaction.epoch_version,
        settings.policy.master_config_version.unwrap_or(0),
    ) == ShieldRecoveryCheckpoint::BeforeCommit
    {
        if prior_failed {
            return Err("Shield awaits a newly verified signed pre-commit retry".into());
        }
        // Crash recovery after the durable marker and before the signed
        // commit. Keep the detector paused; the next policy sync re-verifies
        // and commits the same signed epoch.
        require_no_unverified_recovery_detector(running)?;
        if transaction.was_running {
            advance_shield_policy_progress(
                &mut transaction,
                ShieldPolicyProgressStage::Paused,
                None,
            )
            .await?;
        }
        return Err("Shield is paused while its signed policy epoch is pending".into());
    }
    if shield_recovery_checkpoint(
        transaction.epoch_version,
        settings.policy.master_config_version.unwrap_or(0),
    ) == ShieldRecoveryCheckpoint::Superseded
    {
        if !prior_failed {
            advance_shield_policy_progress(
                &mut transaction,
                ShieldPolicyProgressStage::Failed,
                Some(ShieldPolicyProgressReason::IntentSuperseded),
            )
            .await?;
        }
        store_shield_policy_transaction(None)?;
        return Ok(());
    }
    if fleet_shield_tuning_hash(&settings.ideal.privacy.privacy_shield) != transaction.expected_hash
    {
        if !prior_failed {
            advance_shield_policy_progress(
                &mut transaction,
                ShieldPolicyProgressStage::Failed,
                Some(ShieldPolicyProgressReason::StoredSettingsMismatch),
            )
            .await?;
        }
        return Err("stored Shield settings differ from the signed policy candidate".into());
    }
    let state = fleet_sync_authoritative_shield_state().await?;
    let state = parse_fleet_shield_state(state)?;
    if shield_policy_intent_is_superseded(&transaction, state.as_ref()) {
        if running {
            if let Some(stop) = state.as_ref().filter(|state| !state.enabled) {
                if let Some(command_id) = stop.command_id.as_deref().filter(|id| {
                    uuid::Uuid::parse_str(id)
                        .ok()
                        .is_some_and(|uuid| !uuid.is_nil() && uuid.to_string() == *id)
                }) {
                    report_fleet_shield_once(
                        app.clone(),
                        reported_for_command,
                        Some(command_id),
                        "stop_waiting_ownership",
                    );
                }
            }
            require_no_unverified_recovery_detector(true)?;
        }
        if !prior_failed {
            advance_shield_policy_progress(
                &mut transaction,
                ShieldPolicyProgressStage::Failed,
                Some(ShieldPolicyProgressReason::IntentSuperseded),
            )
            .await?;
        }
        store_shield_policy_transaction(None)?;
        return Ok(());
    }
    if prior_failed {
        // Retry only after the committed epoch, stored values and latest
        // desired state have been revalidated. A fresh attempt begins with
        // Received and can then observe/repair the native state.
        transaction.attempt_id = uuid::Uuid::new_v4().to_string();
        transaction.attempt_count = transaction.attempt_count.saturating_add(1).max(1);
        transaction.last_stage = None;
        transaction.retry_not_before_ms = 0;
        store_shield_policy_transaction(Some(&transaction))?;
        advance_shield_policy_progress(&mut transaction, ShieldPolicyProgressStage::Received, None)
            .await?;
    }
    if !transaction.was_running {
        require_no_unverified_recovery_detector(running)?;
        advance_shield_policy_progress(
            &mut transaction,
            ShieldPolicyProgressStage::SettingsApplied,
            None,
        )
        .await?;
        advance_shield_policy_progress(
            &mut transaction,
            ShieldPolicyProgressStage::Verifying,
            None,
        )
        .await?;
        advance_shield_policy_progress(&mut transaction, ShieldPolicyProgressStage::Verified, None)
            .await?;
        crate::settings::patch_settings(serde_json::json!({ "app": { "fleet": {
            "privacyShieldStoppedPolicyHold": {
                "epochVersion": transaction.epoch_version,
                "shieldRevision": transaction.shield_revision,
                "commandId": state.as_ref().and_then(|state| state.command_id.clone()),
            }
        }}}))?;
        store_shield_policy_transaction(None)?;
        return Ok(());
    }
    let local_session = !transaction.was_fleet_owned
        && transaction.pre_pause_mode.is_some()
        && state
            .as_ref()
            .is_none_or(|state| !state.enabled && state.command_id.is_none());
    let state = if local_session {
        crate::settings::FleetShieldDesiredState {
            enabled: true,
            mode: transaction
                .pre_pause_mode
                .clone()
                .ok_or("pre-pause local Shield mode is unavailable")?,
            revision: transaction.shield_revision,
            updated_at: String::new(),
            command_id: None,
        }
    } else {
        state.ok_or_else(|| "Shield desired state is unavailable".to_string())?
    };
    let mut params = if local_session {
        local_shield_restart_params(
            &state.mode,
            transaction
                .pre_pause_camera_index
                .ok_or("pre-pause local Shield camera is unavailable")?,
            transaction
                .pre_pause_native_options
                .as_ref()
                .ok_or("pre-pause local Shield options are unavailable")?,
            &settings.ideal.privacy.privacy_shield,
            settings.app.local_privacy_shield_look_away_delay_seconds,
            fleet_policy_active.map(|policy| policy.0),
        )?
    } else {
        fleet_shield_start_params(&state, &settings.ideal.privacy.privacy_shield)?
    };
    if !local_session {
        params.insert(
            "LookAwayDelaySeconds".into(),
            fleet_policy_active
                .map_or(10, |policy| policy.0)
                .to_string(),
        );
        params.insert(
            "CheckGaze".into(),
            fleet_policy_active
                .is_none_or(|policy| policy.1)
                .to_string(),
        );
        if let Some(policy) = fleet_policy_active {
            params.insert("CaptureOnDevice".into(), policy.2.to_string());
            params.insert("CaptureOnMultiFace".into(), policy.3.to_string());
            params.insert("FleetVideoOnly".into(), "true".into());
        }
    }
    if local_session {
        if let Some((_, enabled, phone, faces)) = fleet_policy_active {
            params.insert("CheckGaze".into(), enabled.to_string());
            params.insert("CaptureOnDevice".into(), phone.to_string());
            params.insert("CaptureOnMultiFace".into(), faces.to_string());
            params.insert("FleetVideoOnly".into(), "true".into());
        }
    }
    if running && !fleet_shield_launch_matches(&native, &state, &params) {
        require_no_unverified_recovery_detector(true)?;
    }
    advance_shield_policy_progress(
        &mut transaction,
        ShieldPolicyProgressStage::SettingsApplied,
        None,
    )
    .await?;
    let started_by_attempt = !running;
    if !running && crate::shield_quota::is_quota_exhausted() {
        advance_shield_policy_progress(
            &mut transaction,
            ShieldPolicyProgressStage::Failed,
            Some(ShieldPolicyProgressReason::StartRejected),
        )
        .await?;
        if let Some(command_id) = state.command_id.as_deref() {
            report_fleet_shield_once(
                app.clone(),
                reported_for_command,
                Some(command_id),
                "quota_exhausted",
            );
        } else {
            report_fleet_shield_local_observation(
                app.clone(),
                reported_for_command,
                "quota_exhausted",
            );
        }
        return Err("Privacy Shield restart is blocked by the daily quota".into());
    }
    let native = if running {
        native
    } else {
        advance_shield_policy_progress(
            &mut transaction,
            ShieldPolicyProgressStage::Restarting,
            None,
        )
        .await?;
        let current = if local_session {
            local_shield_intent_still_current(&transaction).await?
        } else {
            fleet_shield_intent_still_current(
                &state,
                Some(transaction.epoch_version),
                &transaction.expected_hash,
            )
            .await?
        };
        if !current {
            advance_shield_policy_progress(
                &mut transaction,
                ShieldPolicyProgressStage::Failed,
                Some(ShieldPolicyProgressReason::IntentSuperseded),
            )
            .await?;
            store_shield_policy_transaction(None)?;
            return Ok(());
        }
        let started = crate::backend::run_backend_script_unlocked_with_origin(
            app.clone(),
            "Start-PrivacyShield".to_string(),
            params.clone(),
            if local_session { None } else { Some("fleet") },
        )
        .await?;
        if started.get("success").and_then(serde_json::Value::as_bool) != Some(true) {
            advance_shield_policy_progress(
                &mut transaction,
                ShieldPolicyProgressStage::Failed,
                Some(ShieldPolicyProgressReason::StartRejected),
            )
            .await?;
            return Err("Shield restart was rejected after policy commit".into());
        }
        privacy_shield_status(app).await?
    };
    advance_shield_policy_progress(&mut transaction, ShieldPolicyProgressStage::Verifying, None)
        .await?;
    if !fleet_shield_running_state(&native)? {
        advance_shield_policy_progress(
            &mut transaction,
            ShieldPolicyProgressStage::Failed,
            Some(ShieldPolicyProgressReason::StartNotObserved),
        )
        .await?;
        return Err("Shield restart was not observed".into());
    }
    if !fleet_shield_launch_matches(&native, &state, &params) {
        if fleet_shield_native_options(&native, true).is_some() {
            advance_shield_policy_progress(
                &mut transaction,
                ShieldPolicyProgressStage::Failed,
                Some(ShieldPolicyProgressReason::NativeOptionsMismatch),
            )
            .await?;
            return Err("Shield native options do not match the signed policy".into());
        }
        // Windows can hide the process command line. Keep Verifying and
        // retry observation without another stop/start cycle.
        return Err("Shield native launch options are unavailable".into());
    }
    let current = if local_session {
        local_shield_intent_still_current(&transaction).await
    } else {
        fleet_shield_intent_still_current(
            &state,
            Some(transaction.epoch_version),
            &transaction.expected_hash,
        )
        .await
    };
    if !matches!(current, Ok(true)) {
        if !stop_after_authority_check(started_by_attempt, &current) {
            return match current {
                Err(error) => Err(error),
                Ok(_) => Err(
                    "newer Shield request is waiting because detector ownership is unverified"
                        .into(),
                ),
            };
        }
        let stopped = crate::backend::run_backend_script_unlocked(
            app.clone(),
            "Stop-PrivacyShield".to_string(),
            HashMap::new(),
        )
        .await?;
        if stopped.get("success").and_then(serde_json::Value::as_bool) != Some(true)
            || fleet_shield_running_state(&privacy_shield_status(app).await?)?
        {
            return Err("newer Shield request could not stop the old session".into());
        }
        if current.is_err() {
            return current.map(|_| ());
        }
        advance_shield_policy_progress(
            &mut transaction,
            ShieldPolicyProgressStage::Failed,
            Some(ShieldPolicyProgressReason::IntentSuperseded),
        )
        .await?;
        store_shield_policy_transaction(None)?;
        return Ok(());
    }
    advance_shield_policy_progress(&mut transaction, ShieldPolicyProgressStage::Verified, None)
        .await?;
    crate::settings::patch_settings(serde_json::json!({ "app": { "fleet": {
        "privacyShieldSessionOwned": !local_session,
        "privacyShieldAppliedRevision": state.revision,
        "privacyShieldAppliedCommandId": state.command_id.clone(),
        "privacyShieldAppliedTuningHash": transaction.expected_hash,
        "privacyShieldStoppedPolicyHold": null,
    }}}))?;
    store_shield_policy_transaction(None)?;
    crate::set_tray_shield_running(app, true);
    report_fleet_shield_once(
        app.clone(),
        reported_for_command,
        state.command_id.as_deref(),
        if !local_session {
            "running_fleet_session"
        } else {
            "running_local_session"
        },
    );
    Ok(())
}

/// Forward one local Windows-notification alert (screen-capture detected,
/// CPU/RAM/network threshold exceeded) to the Fleet console, carrying the
/// SAME concrete detail the local toast already showed. Callers MUST check
/// the corresponding `notifications.<type>.reportToFleet` setting before
/// calling this — this command does not re-check it, matching
/// `fleet_report_privacy_shield_status`'s division of responsibility (the
/// caller decides IF to report; this only decides HOW).
#[tauri::command]
pub async fn fleet_report_local_alert(
    alert_type: String,
    detail: serde_json::Value,
) -> Result<serde_json::Value, String> {
    crate::license::require_service_feature("fleet")?;
    // The Pro agent owns device enrollment. A second Windows user's local
    // app.fleet.enabled cache can be false while that machine agent is live;
    // Pro must check its shared machine status before accepting this alert.
    crate::sidecar::dispatch_paid_command(
        "fleet_agent_local_alert",
        serde_json::json!({
            "alertType": alert_type,
            "detail": detail,
            "occurredAt": chrono::Utc::now().to_rfc3339(),
        }),
    )
    .await
}

/// Queue a content-minimized security alert when the Fleet administrator has
/// required reporting for every device alert. Background monitors use this
/// instead of reading a UI-specific notification preference: the signed,
/// lockable master policy is the sole decision point.
///
/// This deliberately accepts only closed metadata chosen by the producer. Do
/// not add device names, paths, clipboard data, or other local evidence here.
pub fn report_required_device_alert(
    alert_type: &'static str,
    class: &'static str,
    severity: &'static str,
) {
    let Ok(settings) = crate::settings::read_settings() else {
        return;
    };
    if !should_report_required_device_alert(&settings) {
        return;
    }

    tauri::async_runtime::spawn(async move {
        if let Err(error) = fleet_report_local_alert(
            alert_type.to_string(),
            serde_json::json!({ "class": class, "severity": severity }),
        )
        .await
        {
            crate::log_message(
                "warn",
                &format!("[Fleet] required device alert could not be queued: {error}"),
            );
        }
    });
}

fn should_report_required_device_alert(settings: &crate::settings::AppSettings) -> bool {
    settings.app.fleet.enabled && settings.ideal.security.require_all_device_alerts_in_fleet
}

/// Hand one content-free Clipboard Guard match to Pro's existing bounded
/// clipboard-event outbox. The Free producer keeps its own pending record
/// until Pro has accepted the stable event id, so a sidecar outage cannot
/// silently discard the match.
pub async fn fleet_report_clipboard_event(
    report: ClipboardEventReport,
    fleet_binding: Option<String>,
) -> Result<serde_json::Value, String> {
    crate::license::require_service_feature("fleet")?;
    let settings = crate::settings::read_settings()?;
    if !settings.app.fleet.enabled {
        return Err("Fleet is not enabled on this device.".to_string());
    }
    let mut args = serde_json::to_value(report)
        .map_err(|_| "Clipboard event could not be encoded".to_string())?;
    args["fleet_binding"] = serde_json::json!(fleet_binding);
    crate::sidecar::dispatch_paid_command("fleet_agent_clipboard_event", args).await
}

/// Request to leave the fleet. Posts to the fleet server's unenroll-request
/// endpoint so an admin (two Operator+ admins under MPA) can approve the
/// departure. Idempotent — calling again while a pending request exists
/// returns the existing record, with fresh approval counts.  The device is
/// NOT disconnected yet; the admin must approve first (see `fleet_disconnect`).
///
/// Applies to every enrolled device, not just `policy.managed` ones — a
/// device is never allowed to silently drop off the fleet unnoticed; the
/// admin console must see and approve every departure.
#[tauri::command]
pub async fn fleet_request_unenroll() -> Result<serde_json::Value, String> {
    crate::license::require_service_feature("fleet")?;

    // KT: delegates the HTTP call entirely to Pro, which authenticates the
    // unenroll request via the per-device HMAC checkin_secret it holds in
    // the AgentSession. Pro returns the server's JSON response.
    crate::sidecar::dispatch_paid_command("fleet_agent_request_unenroll", serde_json::Value::Null)
        .await
}

/// Read the current managed-unenroll status without re-submitting it.
/// Authentication failures leave approval unconfirmed.
#[tauri::command]
pub async fn fleet_unenroll_status() -> Result<serde_json::Value, String> {
    crate::license::require_service_feature("fleet")?;
    crate::sidecar::dispatch_paid_command("fleet_agent_unenroll_status", serde_json::Value::Null)
        .await
}

/// Stop the approved Pro session and persist enabled=false to settings.
/// Service credential removal is reported separately when it cannot be confirmed.
///
/// Succeeds only when the server reports an approved unenroll request.
/// An authentication failure does not establish approval. Until approved the
/// command returns an error so the UI can request approval first. A partial
/// local removal may be retried while this process still owns its session fence;
/// approval and the retry record are intentionally not persisted across restart.
#[tauri::command]
pub async fn fleet_disconnect() -> Result<serde_json::Value, String> {
    lifecycle_lease::run(async move { fleet_disconnect_locked().await }).await
}

async fn fleet_disconnect_locked() -> Result<serde_json::Value, String> {
    crate::license::require_service_feature("fleet")?;
    let _connection = FLEET_CONNECT_GATE
        .try_lock()
        .map_err(|_| "A Fleet connection change is already in progress".to_string())?;

    let existing = pending_removal()
        .lock()
        .map_err(|_| "Fleet removal state is unavailable")?
        .clone();
    if let Some(pending) = existing {
        return finish_pending_removal(pending).await;
    }

    crate::settings::invalidate_cache();
    let settings_binding =
        crate::settings::fleet_enrollment::removal_binding(&crate::settings::read_settings()?);

    // Snapshot the optional service credential fence before the server check.
    // A later enrollment/rotation must not be cleared by this older request.
    let service_before = tokio::time::timeout(
        std::time::Duration::from_millis(100),
        crate::svc_client::call(
            "svc.fleet.contact_observation",
            serde_json::json!({"operation":"get"}),
        ),
    )
    .await
    .ok()
    .and_then(Result::ok);
    let expected_device = crate::settings::read_settings()
        .ok()
        .map(|settings| settings.device_id);

    // Ask Pro for an explicit approval result; authentication errors are not
    // evidence that the server approved removal.
    let status_result = crate::sidecar::dispatch_paid_command(
        "fleet_agent_unenroll_status",
        serde_json::Value::Null,
    )
    .await;

    let approved = match &status_result {
        Ok(v) if explicit_unenroll_approval(v) => true,
        // Only a server status explicitly reporting pending/none is a
        // known lack of approval. Older Pro builds synthesized `revoked`
        // from any 401; that is not evidence of removal.
        Ok(v) if v.get("approved").and_then(Value::as_bool) == Some(false)
            && matches!(v.get("status").and_then(Value::as_str), Some("pending" | "none")) => false,
        Ok(_) => return Err("Could not verify Fleet removal status. Check the connection or contact an administrator, then retry.".to_string()),
        Err(_) => false,
    };

    if !approved {
        // KT: don't always blame "admin approval required" — that specific
        // message is only true when Pro reached the server and it said
        // not-yet-approved. Pro can also fail here because it's mid
        // auto-reconnect (a fresh sidecar process hasn't re-established its
        // AgentSession/checkin_secret yet — see fleet_push::request_unenroll's
        // "not connected — enroll first") or because the sidecar is simply
        // unreachable. Both are transient and have nothing to do with
        // approval status, so a distinct message points the user at
        // "retry" instead of "wait on your admin".
        if let Err(e) = &status_result {
            if e.contains("not connected — enroll first") {
                return Err(
                    "Fleet agent is still reconnecting to the server after a restart — wait a few seconds and try Disconnect again."
                        .to_string(),
                );
            }
            if is_transport_err(e) {
                return Err(
                    "Could not reach the Pro sidecar to check unenroll approval — try again."
                        .to_string(),
                );
            }
            return Err("Could not verify Fleet removal status. Check the connection or contact an administrator, then retry.".to_string());
        }
        return Err(
            "Admin approval is required to disconnect this device. Use 'Request to leave' to submit a request."
                .to_string(),
        );
    }
    let status = status_result.map_err(|_| "Could not verify Fleet removal status")?;
    let fence = status
        .get("sessionFence")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or("Could not bind Fleet removal to the current agent; reconnect and retry")?
        .to_owned();
    let service_trust = status.get("serviceTrust").filter(|value| !value.is_null());
    let service_token = service_before
        .as_ref()
        .filter(|value| {
            status.get("serviceFenceReady").and_then(Value::as_bool) == Some(true)
                && value.get("deviceId").and_then(Value::as_str) == expected_device.as_deref()
                && service_trust.is_some()
                && value.get("serviceTrust") == service_trust
                && value
                    .get("connection_token")
                    .and_then(Value::as_str)
                    .is_some()
                && value.get("connection_token") == status.get("serviceFenceToken")
        })
        .and_then(|value| value.get("credential_clear_token"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let connection_token = service_before
        .as_ref()
        .and_then(|value| value.get("connection_token"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let pending = PendingRemoval {
        fence,
        settings_binding,
        service_token,
        connection_token,
        settings_disabled: false,
    };
    *pending_removal()
        .lock()
        .map_err(|_| "Fleet removal state is unavailable")? = Some(pending.clone());
    finish_pending_removal(pending).await
}

fn pending_removal() -> &'static Mutex<Option<PendingRemoval>> {
    static PENDING: std::sync::OnceLock<Mutex<Option<PendingRemoval>>> = std::sync::OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(None))
}

async fn finish_pending_removal(pending: PendingRemoval) -> Result<Value, String> {
    removal::finish(&RemovalBackend, pending).await
}

struct RemovalBackend;
impl removal::RemovalBackend for RemovalBackend {
    async fn stop(&self, fence: &str) -> Result<Value, String> {
        crate::sidecar::dispatch_paid_command(
            "fleet_agent_disconnect",
            serde_json::json!({"sessionFence":fence}),
        )
        .await
    }
    fn disable(&self, binding: &Value) -> Result<(), String> {
        crate::settings::invalidate_cache();
        crate::settings::fleet_enrollment::disable_if_binding(binding)
            .map_err(|_| "Fleet agent stopped, but its settings could not be disabled. Retry removal before restarting the app.".to_string())?;
        crate::paste_monitor::clear_paste_monitor_fleet_policy_on_unenroll();
        Ok(())
    }
    fn save(&self, pending: Option<PendingRemoval>) -> Result<(), String> {
        *pending_removal()
            .lock()
            .map_err(|_| "Fleet removal state is unavailable")? = pending;
        Ok(())
    }
    async fn clear(&self, token: &str, connection_token: &str) -> removal::ClearResult {
        let result = tokio::time::timeout(std::time::Duration::from_millis(500),
            crate::svc_client::call("svc.fleet.contact_observation", serde_json::json!({"operation":"clear", "token":token,"connection_token":connection_token})),
        ).await.ok().and_then(Result::ok)
            .and_then(|value| value.get("cleared").and_then(Value::as_bool));
        match result {
            Some(true) => removal::ClearResult::Cleared,
            Some(false) => removal::ClearResult::Rejected,
            None => removal::ClearResult::Unconfirmed,
        }
    }
}

fn explicit_unenroll_approval(value: &Value) -> bool {
    value.get("approved").and_then(Value::as_bool) == Some(true)
        && value.get("status").and_then(Value::as_str) == Some("approved")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn unenroll_requires_explicit_approved_status_not_synthetic_401_mapping() {
        assert!(super::explicit_unenroll_approval(
            &json!({"approved":true,"status":"approved"})
        ));
        for value in [
            json!({"approved":true,"status":"revoked"}),
            json!({"token_revoked":true}),
            json!({"approved":false,"status":"pending"}),
            json!({"approved":true}),
        ] {
            assert!(!super::explicit_unenroll_approval(&value));
        }
    }

    #[test]
    fn service_enrollment_stages_only_configured_valid_origins() {
        assert_eq!(
            super::enrollment_origins(
                "http://primary.test",
                Some("https://mesh.test/; https://mesh.test")
            ),
            vec!["http://primary.test", "https://mesh.test"]
        );
        assert_eq!(
            super::enrollment_origins("http://primary.test", Some("http://unsafe-failover.test")),
            vec!["http://primary.test"]
        );
        assert_eq!(
            super::enrollment_origins("http://primary.test", Some("https://mesh.test/path")),
            vec!["http://primary.test"]
        );
    }

    #[test]
    fn service_contact_history_is_bound_to_the_requested_endpoint() {
        let record = json!({"deviceId":"one", "observation":{"observed_unix_ms":1000}});
        assert_eq!(
            super::bound_service_contact_status("one", &record)["observation"]["observed_unix_ms"],
            1000
        );
        assert!(super::bound_service_contact_status("two", &record)["observation"].is_null());
        assert!(super::bound_service_contact_status("", &json!({}))["observation"].is_null());
    }

    #[test]
    fn shield_start_failure_preserves_only_closed_diagnostics() {
        let ready = serde_json::json!({"cameraAvailable": true});
        for code in [
            "runtime_dependency_missing",
            "model_download_failed",
            "model_invalid",
            "camera_busy",
        ] {
            assert_eq!(
                super::fleet_shield_start_failure(
                    &serde_json::json!({"diagnosticCode": code, "message": "private data"}),
                    &ready
                ),
                code
            );
        }
        assert_eq!(
            super::fleet_shield_start_failure(
                &serde_json::json!({"diagnosticCode": "runtime_unavailable"}),
                &ready
            ),
            "runtime_dependency_missing"
        );
        assert_eq!(
            super::fleet_shield_start_failure(
                &serde_json::json!({"diagnosticCode": "private data"}),
                &ready
            ),
            "start_failed"
        );
        assert_eq!(
            super::fleet_shield_start_failure(
                &serde_json::json!({}),
                &serde_json::json!({"cameraAvailable": false, "cameraStatus": "camera_busy"})
            ),
            "camera_busy"
        );
    }

    #[test]
    fn authority_read_error_rolls_back_only_the_newly_started_detector() {
        let unavailable = Err("authority unavailable".to_string());
        assert!(super::stop_after_authority_check(true, &unavailable));
        assert!(!super::stop_after_authority_check(false, &unavailable));
        assert!(super::stop_after_authority_check(true, &Ok(false)));
        assert!(!super::stop_after_authority_check(false, &Ok(false)));
        assert!(!super::stop_after_authority_check(true, &Ok(true)));
    }

    #[test]
    fn recovery_waits_instead_of_stopping_an_unverified_running_detector() {
        let error = super::require_no_unverified_recovery_detector(true).unwrap_err();
        assert!(error.contains("waiting"));
        assert!(error.contains("ownership"));
        assert!(super::require_no_unverified_recovery_detector(false).is_ok());
    }

    #[test]
    fn only_explicit_not_provisioned_service_rejection_allows_provisioning() {
        assert!(super::service_policy_not_provisioned(
            "service rejected request: fleet_policy_rejected (not_provisioned) [operation 42]"
        ));
        for error in [
            "service rejected request: fleet_policy_rejected (rollback) [operation 42]",
            "service rejected request: fleet_policy_rejected (conflicting_revision) [operation 42]",
            "service rejected request: forbidden (not_provisioned) [operation 42]",
            "service rejected request: fleet_policy_rejected (not_provisioned) [operation forged]",
            "service unavailable",
        ] {
            assert!(!super::service_policy_not_provisioned(error), "{error}");
        }
    }

    fn signed_shield_envelope() -> (
        crate::settings::AppSettings,
        wincmd_shared::fleet::PolicyEnvelope,
    ) {
        use base64::Engine as _;
        use ed25519_dalek::Signer as _;
        let key = ed25519_dalek::SigningKey::from_bytes(&[47; 32]);
        let signer =
            base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes());
        let mut settings = crate::settings::create_default_settings();
        settings.device_id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into();
        settings.policy.fleet_signing_key = Some(signer.clone());
        let mut envelope = wincmd_shared::fleet::PolicyEnvelope {
            org_id: wincmd_shared::fleet::OrgId("test-org".into()),
            device_id: wincmd_shared::fleet::DeviceId(settings.device_id.clone()),
            enrollment_generation: Some("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb".into()),
            config_revision: Some(5),
            resolution_revision: Some(8),
            config: None,
            shield: None,
            shield_revision: 9,
            clipboard_guard_enabled: false,
            signer_key: signer,
            signature: String::new(),
        };
        envelope.signature = base64::engine::general_purpose::STANDARD
            .encode(key.sign(&envelope.preimage()).to_bytes());
        (settings, envelope)
    }

    fn attach_signed_config(envelope: &mut wincmd_shared::fleet::PolicyEnvelope, version: i64) {
        use base64::Engine as _;
        use ed25519_dalek::Signer as _;
        let key = ed25519_dalek::SigningKey::from_bytes(&[47; 32]);
        let mut config = wincmd_shared::fleet::ConfigEpoch {
            org_id: envelope.org_id.clone(),
            version,
            config_json: json!({}),
            target_kind: "org".into(),
            target_id: None,
            locked_paths: vec![],
            managed: false,
            signature: String::new(),
            signer_key: envelope.signer_key.clone(),
        };
        let preimage =
            wincmd_shared::fleet::epoch_preimage(&wincmd_shared::fleet::EpochSigningInput {
                version: config.version,
                config: &config.config_json,
                locked_paths: &config.locked_paths,
                managed: config.managed,
                target_kind: &config.target_kind,
                target_id: config.target_id.as_deref(),
            });
        config.signature =
            base64::engine::general_purpose::STANDARD.encode(key.sign(&preimage).to_bytes());
        envelope.config_revision = Some(version);
        envelope.config = Some(config);
        envelope.signature = base64::engine::general_purpose::STANDARD
            .encode(key.sign(&envelope.preimage()).to_bytes());
    }

    #[test]
    fn recovery_operator_key_bridge_accepts_only_canonical_public_key() {
        use base64::{engine::general_purpose::STANDARD,Engine};
        let key=STANDARD.encode([7u8;32]);
        assert!(super::validate_recovery_operator_key(&key).is_ok());
        assert!(super::validate_recovery_operator_key(key.trim_end_matches('=')).is_err());
        assert!(super::validate_recovery_operator_key(&format!(" {key}")).is_err());
        assert!(super::validate_recovery_operator_key(&STANDARD.encode([7u8;31])).is_err());
    }

    #[test]
    #[allow(clippy::assertions_on_constants)] // asserts a build-time readiness flag stays off
    fn recovery_policy_needs_current_service_identity_and_never_trusts_equal_epoch() {
        let (mut settings, mut envelope) = signed_shield_envelope();
        settings.policy.master_config_version = Some(5);
        attach_signed_config(&mut envelope, 6);
        let trust = json!({"service_enabled":true,"trust":{"org_id":envelope.org_id.0,"device_id":envelope.device_id.0,"signer_key":envelope.signer_key,"enrollment_generation":envelope.enrollment_generation}});
        let response = json!({"trust_bound":true,"policy":envelope});
        assert_eq!(super::recovery_policy_candidate(&settings,&trust,&response).unwrap().unwrap()["epoch"]["version"],6);
        let mut mismatch=trust.clone(); mismatch["trust"]["enrollment_generation"]=json!("cccccccc-cccc-4ccc-8ccc-cccccccccccc");
        assert!(super::recovery_policy_candidate(&settings,&mismatch,&response).is_err());
        let mut forged=response.clone(); forged["policy"]["shield_revision"]=json!(10);
        assert!(super::recovery_policy_candidate(&settings,&trust,&forged).is_err());
        settings.policy.master_config_version=Some(6);
        assert!(super::recovery_policy_candidate(&settings,&trust,&response).is_err());
        settings.policy.master_config_version=Some(7);
        assert!(super::recovery_policy_candidate(&settings,&trust,&response).is_err());
        assert!(!super::RECOVERY_POLICY_APPLY_READY);
    }

    #[test]
    fn missing_effective_config_is_reported_without_clearing_the_profile() {
        let (mut settings, envelope) = signed_shield_envelope();
        settings.policy.master_config_version = Some(5);
        settings.policy.locked_paths = vec!["privacy.privacyShield.blurOpacity".into()];
        let service = json!({"trust_bound": true, "policy": envelope});
        assert_eq!(
            super::shield_profile_status(&settings, &service),
            "effective_config_unavailable"
        );
        assert_eq!(settings.policy.master_config_version, Some(5));
        assert_eq!(
            settings.policy.locked_paths,
            vec!["privacy.privacyShield.blurOpacity"]
        );
        assert_eq!(
            super::shield_profile_status(&settings, &json!({"trust_bound": true, "policy": {}})),
            "unverified"
        );
    }

    #[test]
    fn protected_shield_handoff_rejects_stale_or_unbound_state() {
        use base64::Engine as _;
        use ed25519_dalek::Signer as _;
        let (mut settings, mut envelope) = signed_shield_envelope();
        settings.policy.master_config_version = Some(5);
        attach_signed_config(&mut envelope, 5);
        let mut handoff = json!({
            "policyAvailable": true,
            "orgId": envelope.org_id.0,
            "deviceId": envelope.device_id.0,
            "enrollmentGeneration": envelope.enrollment_generation,
            "configRevision": 5,
            "resolutionRevision": 8,
            "shieldRevision": 9,
            "shieldState": null,
        });
        let service = json!({"trust_bound": true, "policy": envelope});
        assert_eq!(
            super::authoritative_shield_state(&settings, &service, &handoff, None, false).unwrap(),
            json!(null)
        );
        for (field, value) in [
            ("policyAvailable", json!(false)),
            ("orgId", json!("other")),
            ("deviceId", json!("another")),
            (
                "enrollmentGeneration",
                json!("cccccccc-cccc-4ccc-8ccc-cccccccccccc"),
            ),
            ("configRevision", json!(6)),
            ("resolutionRevision", json!(9)),
            ("shieldRevision", json!(10)),
            (
                "shieldState",
                json!({"enabled":true,"mode":"notify_only","revision":9,"updatedAt":"now","commandId":null}),
            ),
        ] {
            let mut changed = handoff.clone();
            changed[field] = value;
            assert!(
                super::authoritative_shield_state(&settings, &service, &changed, None, false)
                    .is_err(),
                "{field}"
            );
        }
        envelope.shield_revision = 10;
        let key = ed25519_dalek::SigningKey::from_bytes(&[47; 32]);
        envelope.signature = base64::engine::general_purpose::STANDARD
            .encode(key.sign(&envelope.preimage()).to_bytes());
        let newer_service = json!({"trust_bound": true, "policy": envelope});
        assert!(super::authoritative_shield_state(
            &settings,
            &newer_service,
            &handoff,
            None,
            false
        )
        .is_err());
        handoff["shieldRevision"] = json!(10);
        assert_eq!(
            super::authoritative_shield_state(&settings, &newer_service, &handoff, None, false)
                .unwrap(),
            json!(null)
        );
    }

    /// Regression: the generation was once taken from the value that
    /// `validate_cached_shield_envelope` returns, which is the pinned SIGNER
    /// key, so no real epoch ever matched the service's trust generation.
    #[test]
    fn the_epoch_generation_is_the_envelopes_enrollment_generation_not_the_signer_key() {
        let (settings, mut envelope) = signed_shield_envelope();
        attach_signed_config(&mut envelope, 1);
        let epoch = serde_json::to_value(envelope.config.as_ref()).unwrap();
        let response = json!({"epoch": epoch, "policyEnvelope": envelope});
        let generation = super::verified_epoch_generation(&settings, &response, &epoch);
        assert_eq!(generation.as_deref(), Some("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"));
        assert_ne!(generation.as_deref(), settings.policy.fleet_signing_key.as_deref());
        // An epoch the envelope does not carry, or a tampered envelope, yields none.
        let other = json!({"version": 99});
        assert_eq!(super::verified_epoch_generation(&settings, &response, &other), None);
        let mut forged = envelope.clone();
        forged.enrollment_generation = Some("cccccccc-cccc-4ccc-8ccc-cccccccccccc".into());
        let response = json!({"epoch": epoch, "policyEnvelope": forged});
        assert_eq!(super::verified_epoch_generation(&settings, &response, &epoch), None);
    }

    #[test]
    fn precommit_requires_the_exact_verified_incoming_envelope() {
        let (mut settings, mut envelope) = signed_shield_envelope();
        settings.policy.master_config_version = Some(5);
        attach_signed_config(&mut envelope, 6);
        let service = json!({"trust_bound": true, "policy": envelope});
        let handoff = json!({"policyAvailable": true, "orgId": envelope.org_id.0,
            "deviceId": envelope.device_id.0, "enrollmentGeneration": envelope.enrollment_generation,
            "configRevision": 6, "resolutionRevision": 8, "shieldRevision": 9, "shieldState": null});
        assert!(
            super::authoritative_shield_state(&settings, &service, &handoff, None, false).is_err()
        );
        assert_eq!(
            super::authoritative_shield_state(
                &settings,
                &service,
                &handoff,
                Some(&envelope),
                false
            )
            .unwrap(),
            json!(null)
        );
        let (_, older) = signed_shield_envelope();
        assert!(super::authoritative_shield_state(
            &settings,
            &service,
            &handoff,
            Some(&older),
            false
        )
        .is_err());
    }

    #[test]
    fn detargeted_stop_requires_exact_protected_identity_and_signed_stop() {
        use base64::Engine as _;
        use ed25519_dalek::Signer as _;
        let (mut settings, mut envelope) = signed_shield_envelope();
        settings.policy.master_config_version = Some(5);
        let command_id = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
        envelope.shield = Some(wincmd_shared::fleet::ShieldDesiredState {
            enabled: false,
            mode: "notify_only".into(),
            revision: 9,
            updated_at: "2026-10-30T00:00:00Z".into(),
            command_id: Some(command_id.into()),
        });
        let key = ed25519_dalek::SigningKey::from_bytes(&[47; 32]);
        envelope.signature = base64::engine::general_purpose::STANDARD
            .encode(key.sign(&envelope.preimage()).to_bytes());
        let handoff = json!({"policyAvailable": true, "orgId": envelope.org_id.0,
            "deviceId": envelope.device_id.0, "enrollmentGeneration": envelope.enrollment_generation,
            "configRevision": 5, "resolutionRevision": 8, "shieldRevision": 9,
            "shieldState": {"enabled":false,"mode":"notify_only","revision":9,
                "updatedAt":"2026-10-30T00:00:00Z","commandId":command_id}});
        let service = json!({"trust_bound": true, "policy": envelope});
        assert!(
            super::authoritative_shield_state(&settings, &service, &handoff, None, false).is_err()
        );
        assert!(
            super::authoritative_shield_state(&settings, &service, &handoff, None, true).is_ok()
        );
        for (field, value) in [
            ("deviceId", json!("other")),
            (
                "enrollmentGeneration",
                json!("cccccccc-cccc-4ccc-8ccc-cccccccccccc"),
            ),
            ("shieldRevision", json!(10)),
            (
                "shieldState",
                json!({"enabled":false,"mode":"notify_only","revision":9,
                "updatedAt":"2026-10-30T00:00:00Z","commandId":"eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"}),
            ),
        ] {
            let mut changed = handoff.clone();
            changed[field] = value;
            assert!(
                super::authoritative_shield_state(&settings, &service, &changed, None, true)
                    .is_err()
            );
        }
        let mut started = envelope.clone();
        started.shield.as_mut().unwrap().enabled = true;
        started.signature = base64::engine::general_purpose::STANDARD
            .encode(key.sign(&started.preimage()).to_bytes());
        assert!(super::authoritative_shield_state(
            &settings,
            &json!({"trust_bound":true,"policy":started}),
            &handoff,
            None,
            true
        )
        .is_err());
        let mut no_command = envelope;
        no_command.shield.as_mut().unwrap().command_id = None;
        no_command.signature = base64::engine::general_purpose::STANDARD
            .encode(key.sign(&no_command.preimage()).to_bytes());
        assert!(super::authoritative_shield_state(
            &settings,
            &json!({"trust_bound":true,"policy":no_command}),
            &handoff,
            None,
            true
        )
        .is_err());
    }

    #[tokio::test]
    async fn detargeted_stop_waits_for_running_detector_and_requires_fresh_stopped_readback() {
        let state = crate::settings::FleetShieldDesiredState {
            enabled: false,
            mode: "notify_only".into(),
            revision: 9,
            updated_at: "2026-10-30T00:00:00Z".into(),
            command_id: Some("dddddddd-dddd-4ddd-8ddd-dddddddddddd".into()),
        };
        let (observed, stopped) = super::check_detargeted_stop_with(
            || std::future::ready(Ok(state.clone())),
            || std::future::ready(Ok(true)),
        )
        .await
        .unwrap();
        assert_eq!(observed, state);
        assert!(!stopped, "a running detector must remain waiting");
        let (_, stopped) = super::check_detargeted_stop_with(
            || std::future::ready(Ok(state.clone())),
            || std::future::ready(Ok(false)),
        )
        .await
        .unwrap();
        assert!(stopped);
        let mut reads = 0;
        let changed = super::check_detargeted_stop_with(
            || {
                reads += 1;
                let mut value = state.clone();
                if reads > 1 {
                    value.revision += 1;
                }
                std::future::ready(Ok(value))
            },
            || std::future::ready(Ok(false)),
        )
        .await;
        assert!(
            changed.is_err(),
            "a newer policy cannot complete the older Stop"
        );
        let mut observations = 0;
        let started = super::check_detargeted_stop_with(
            || std::future::ready(Ok(state.clone())),
            || {
                observations += 1;
                std::future::ready(Ok(observations > 1))
            },
        )
        .await;
        assert!(
            started.is_err(),
            "a detector that restarts before confirmation is not stopped"
        );
        let unreadable = super::check_detargeted_stop_with(
            || std::future::ready(Ok(state.clone())),
            || std::future::ready(Err("native status unavailable".to_string())),
        )
        .await;
        assert!(
            unreadable.is_err(),
            "unavailable native status is not a stopped observation"
        );
    }

    #[tokio::test]
    async fn shield_only_signed_revision_reaches_service_without_a_new_config_epoch() {
        for epoch in [serde_json::Value::Null, json!({"version": 5})] {
            let (settings, envelope) = signed_shield_envelope();
            let response = json!({"epoch": epoch, "policyEnvelope": envelope});
            let installed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let captured = installed.clone();
            super::refresh_cached_service_shield_policy_with(
                &response,
                || Ok(settings),
                move |policy, _| async move {
                    captured.lock().unwrap().push(policy.shield_revision);
                    Ok(())
                },
            )
            .await
            .unwrap();
            assert_eq!(*installed.lock().unwrap(), vec![9]);
        }
    }

    #[tokio::test]
    async fn shield_only_service_refresh_rejects_unbound_or_forged_envelopes() {
        for attack in ["device", "generation", "signer", "signature"] {
            let (settings, mut envelope) = signed_shield_envelope();
            match attack {
                "device" => envelope.device_id.0 = "another-device".into(),
                "generation" => envelope.enrollment_generation = None,
                "signer" => envelope.signer_key = "untrusted".into(),
                _ => envelope.shield_revision += 1,
            }
            let response = json!({"epoch": null, "policyEnvelope": envelope});
            let called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let captured = called.clone();
            let result = super::refresh_cached_service_shield_policy_with(
                &response,
                || Ok(settings),
                move |_, _| async move {
                    captured.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                },
            )
            .await;
            assert!(result.is_err(), "{attack}");
            assert!(
                !called.load(std::sync::atomic::Ordering::SeqCst),
                "{attack}"
            );
        }
    }

    #[tokio::test]
    async fn shield_only_service_refresh_reports_store_failure_and_keeps_legacy_no_envelope() {
        let (settings, envelope) = signed_shield_envelope();
        let response = json!({"epoch": null, "policyEnvelope": envelope});
        let result = super::refresh_cached_service_shield_policy_with(
            &response,
            || Ok(settings),
            |_, _| async { Err("service unavailable".to_string()) },
        )
        .await;
        assert_eq!(result.unwrap_err(), "service unavailable");
        super::refresh_cached_service_shield_policy_with(
            &json!({"epoch": null}),
            || Err("settings should not be read".to_string()),
            |_, _| async { Err("service should not be called".to_string()) },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn zero_revision_envelope_is_verified_and_sent_to_service_for_rollback_checks() {
        use base64::Engine as _;
        use ed25519_dalek::Signer as _;
        let (settings, mut envelope) = signed_shield_envelope();
        envelope.shield_revision = 0;
        let key = ed25519_dalek::SigningKey::from_bytes(&[47; 32]);
        envelope.signature = base64::engine::general_purpose::STANDARD
            .encode(key.sign(&envelope.preimage()).to_bytes());
        let response = json!({"epoch": null, "policyEnvelope": envelope});
        let result = super::refresh_cached_service_shield_policy_with(
            &response,
            || Ok(settings),
            |policy, _| async move {
                assert_eq!(policy.shield_revision, 0);
                Err("rollback".to_string())
            },
        )
        .await;
        assert_eq!(result.unwrap_err(), "rollback");
    }

    #[test]
    fn machine_trust_repair_is_bound_to_the_same_link_and_never_requests_leave() {
        use base64::Engine as _;
        let mut current = crate::settings::create_default_settings();
        let key = base64::engine::general_purpose::STANDARD.encode(
            ed25519_dalek::SigningKey::from_bytes(&[37; 32])
                .verifying_key()
                .to_bytes(),
        );
        current.app.fleet.enabled = true;
        current.app.fleet.dispatch = true;
        current.app.fleet.server_url = "https://fleet.example.invalid".into();
        current.app.fleet.signing_key_pub = key.clone();
        current.policy.fleet_signing_key = Some(key.clone());
        let plan = crate::settings::fleet_enrollment::ConnectionPlan::new(
            &current,
            current.app.fleet.server_url.clone(),
            true,
            key.clone(),
        )
        .unwrap();
        let binding = plan.confirmation_binding();
        assert!(super::repair_connection_matches(&plan, &binding));
        current.device_id = uuid::Uuid::new_v4().to_string();
        let changed = crate::settings::fleet_enrollment::ConnectionPlan::new(
            &current,
            current.app.fleet.server_url.clone(),
            true,
            key,
        )
        .unwrap();
        assert!(!super::repair_connection_matches(&changed, &binding));

        let source = include_str!("fleet_agent.rs");
        let repair = source
            .split("pub async fn fleet_repair_machine_trust")
            .nth(1)
            .unwrap()
            .split("fn repair_connection_matches")
            .next()
            .unwrap();
        let connect = source
            .split("async fn fleet_connect_inner_locked(")
            .nth(1)
            .unwrap()
            .split("pub async fn fleet_status")
            .next()
            .unwrap();
        for forbidden in [
            "fleet_request_unenroll",
            "fleet_disconnect",
            "fleet_agent_disconnect",
            "fleet_agent_request_unenroll",
        ] {
            assert!(
                !repair.contains(forbidden),
                "repair must not call {forbidden}"
            );
            assert!(
                !connect.contains(forbidden),
                "connect must not call {forbidden}"
            );
        }
    }

    #[test]
    fn fresh_profile_cannot_bypass_machine_fleet_policy() {
        let fresh = crate::settings::create_default_settings();
        assert!(super::verify_shield_profile_against_service(
            &fresh,
            &json!({"trust_bound": true, "policy": null})
        )
        .is_err());
        assert!(
            super::verify_shield_profile_against_service(&fresh, &json!({"policy": null})).is_err()
        );
        assert!(super::verify_shield_profile_against_service(
            &fresh,
            &json!({"trust_bound": false, "policy": null})
        )
        .is_ok());
        let mut stale = fresh;
        stale.policy.master_config_version = Some(7);
        assert!(super::verify_shield_profile_against_service(
            &stale,
            &json!({"trust_bound": false, "policy": null})
        )
        .is_err());
    }

    #[test]
    fn local_shield_can_start_with_stale_fleet_settings_only_when_service_confirms_unbound() {
        use super::LocalShieldStartProfile;

        let (mut stale, _) = signed_shield_envelope();
        stale.policy.master_config_version = Some(7);
        stale.app.fleet.enabled = true;
        let unbound = json!({
            "trust_bound": false, "policy": null,
            "trust_generation": null, "trust_generation_confirmed": false,
        });
        assert_eq!(
            super::local_shield_start_profile(&stale, &unbound),
            Ok(LocalShieldStartProfile::Unbound),
        );
        assert!(super::verify_shield_profile_against_service(&stale, &unbound).is_err());
        for response in [
            json!({"policy": null}),
            json!({"trust_bound": false}),
            json!({"trust_bound": false, "policy": {}}),
            json!({"trust_bound": false, "policy": null, "trust_generation": "present"}),
            json!({"trust_bound": false, "policy": null, "trust_generation_confirmed": true}),
            json!({"trust_bound": true, "policy": null}),
        ] {
            assert!(super::local_shield_start_profile(&stale, &response).is_err());
        }
    }

    #[test]
    fn local_shield_on_a_bound_machine_requires_its_verified_fleet_epoch() {
        use super::LocalShieldStartProfile;

        let (mut settings, mut envelope) = signed_shield_envelope();
        attach_signed_config(&mut envelope, 5);
        let service = json!({"trust_bound": true, "policy": envelope});
        settings.policy.master_config_version = Some(4);
        assert!(super::local_shield_start_profile(&settings, &service).is_err());
        settings.policy.master_config_version = Some(5);
        assert_eq!(
            super::local_shield_start_profile(&settings, &service),
            Ok(LocalShieldStartProfile::FleetBound(None)),
        );
    }

    #[test]
    fn service_trust_replacement_requires_confirmed_identity_change() {
        let old = json!({"org_id":"org-a","device_id":"device-a","enrollment_generation":"generation-a","signer_key":"key-a"});
        let new = json!({"org_id":"org-b","device_id":"device-a","enrollment_generation":"generation-b","signer_key":"key-b"});
        assert_eq!(
            super::service_enrollment_action(None, &new, false).unwrap(),
            Some("svc.fleet.provision_trust")
        );
        assert_eq!(
            super::service_enrollment_action(Some(&old), &old, false).unwrap(),
            None
        );
        assert!(super::service_enrollment_action(Some(&old), &new, false).is_err());
        assert_eq!(
            super::service_enrollment_action(Some(&old), &new, true).unwrap(),
            Some("svc.fleet.replace_trust")
        );
    }

    #[test]
    fn status_bridge_forwards_only_a_detector_confirmed_mode() {
        assert_eq!(
            super::fleet_shield_reported_mode(&json!({ "activeMode": "notify_only" })),
            Some("notify_only".to_string())
        );
        assert_eq!(
            super::fleet_shield_reported_mode(&json!({ "activeMode": "blur_notify" })),
            Some("blur_notify".to_string())
        );
        // Process-status gaps and unbounded values cannot become a Fleet
        // receipt. The server will keep the command unverified instead.
        assert_eq!(super::fleet_shield_reported_mode(&json!({})), None);
        assert_eq!(
            super::fleet_shield_reported_mode(&json!({ "activeMode": "blur_everything" })),
            None
        );
    }

    #[test]
    fn native_fleet_supervisor_preserves_notify_only_without_blur() {
        let state = crate::settings::FleetShieldDesiredState {
            enabled: true,
            mode: "notify_only".to_string(),
            revision: 9,
            updated_at: "2026-09-15T10:00:00Z".to_string(),
            command_id: Some("command-9".to_string()),
        };
        let shield = crate::settings::PrivacyShieldSettings {
            gaze_detection_enabled: Some(true),
            anti_peeping_enabled: Some(true),
            camera_hunter_enabled: Some(true),
            ..Default::default()
        };
        let params = super::fleet_shield_start_params(&state, &shield).unwrap();
        assert_eq!(params["LookAwayDelaySeconds"], "10");
        assert_eq!(params["CheckGaze"], "true");
        assert_eq!(params["CheckFaces"], "true");
        assert_eq!(params["CheckPhone"], "true");
        assert_eq!(params["BlurGaze"], "false");
        assert_eq!(params["BlurFaces"], "false");
        assert_eq!(params["BlurPhone"], "false");
        assert_eq!(params["Mode"], "notify_only");
        let mut explicit = shield.clone();
        explicit.look_away_delay_seconds = Some(0);
        assert_eq!(
            super::fleet_shield_start_params(&state, &explicit).unwrap()["LookAwayDelaySeconds"],
            "0"
        );
        explicit.look_away_delay_seconds = Some(23);
        assert_eq!(
            super::fleet_shield_start_params(&state, &explicit).unwrap()["LookAwayDelaySeconds"],
            "23"
        );
        explicit.look_away_delay_seconds = Some(301);
        assert!(super::fleet_shield_start_params(&state, &explicit).is_err());
    }

    #[test]
    fn signed_detector_policy_defaults_enabled_and_rejects_malformed_values() {
        assert!(super::signed_shield_look_away_detection(&serde_json::json!({})).unwrap());
        assert!(!super::signed_shield_look_away_detection(
            &serde_json::json!({"lookAwayDetectionEnabled":false})
        )
        .unwrap());
        assert!(super::signed_shield_look_away_detection(
            &serde_json::json!({"lookAwayDetectionEnabled":"false"})
        )
        .is_err());
    }

    #[test]
    fn fleet_signed_shield_settings_reach_launch_parameters() {
        let shield: crate::settings::PrivacyShieldSettings = serde_json::from_value(serde_json::json!({
            "lookAwayDelaySeconds": 25, "lookAwayDetectionEnabled": false, "wakeDelaySeconds": 550, "modelSize": "small",
            "confidenceThreshold": 0.7, "blurOpacity": 180, "captureSpeed": 2,
            "gazeDetectionEnabled": false, "antiPeepingEnabled": true, "cameraHunterEnabled": false,
            "detectionBufferFrames": 3, "deviceWakeMultiplier": 4, "multiFaceWakeMultiplier": 6
        })).unwrap();
        let state = crate::settings::FleetShieldDesiredState {
            enabled: true,
            mode: "blur_notify".into(),
            revision: 1,
            updated_at: String::new(),
            command_id: None,
        };
        let params = super::fleet_shield_start_params(&state, &shield).unwrap();
        for (key, value) in [
            ("LookAwayDelaySeconds", "25"),
            ("WakeDelayMs", "550"),
            ("ModelLevel", "small"),
            ("Confidence", "0.7"),
            ("OverlayOpacity", "180"),
            ("CaptureSpeed", "2"),
            ("CheckGaze", "false"),
            ("BlurGaze", "false"),
            ("BlurFaces", "true"),
            ("BlurPhone", "false"),
            ("BufferFrames", "3"),
            ("DeviceWakeMultiplier", "4"),
            ("MultiFaceWakeMultiplier", "6"),
        ] {
            assert_eq!(params[key], value, "{key}");
        }
    }

    #[test]
    fn explicit_blur_mode_survives_all_blur_triggers_being_disabled() {
        let state = crate::settings::FleetShieldDesiredState {
            enabled: true,
            mode: "blur_notify".to_string(),
            revision: 9,
            updated_at: "2026-09-15T10:00:00Z".to_string(),
            command_id: Some("command-9".to_string()),
        };
        let shield = crate::settings::PrivacyShieldSettings {
            gaze_detection_enabled: Some(false),
            anti_peeping_enabled: Some(false),
            camera_hunter_enabled: Some(false),
            ..Default::default()
        };
        let params = super::fleet_shield_start_params(&state, &shield).unwrap();
        assert_eq!(params["Mode"], "blur_notify");
        assert_eq!(params["BlurGaze"], "false");
        assert_eq!(params["BlurFaces"], "false");
        assert_eq!(params["BlurPhone"], "false");
    }

    #[test]
    fn policy_hash_changes_for_each_fleet_shield_field() {
        let mut shield = crate::settings::PrivacyShieldSettings::default();
        let original = super::fleet_shield_tuning_hash(&shield);
        shield.look_away_delay_seconds = Some(12);
        assert_ne!(super::fleet_shield_tuning_hash(&shield), original);
        shield.look_away_delay_seconds = None;
        shield.wake_delay_seconds = Some(160);
        assert_ne!(super::fleet_shield_tuning_hash(&shield), original);
        shield.wake_delay_seconds = None;
        shield.device_wake_multiplier = Some(6.0);
        assert_ne!(super::fleet_shield_tuning_hash(&shield), original);
        shield.device_wake_multiplier = None;
        shield.multi_face_wake_multiplier = Some(6.0);
        assert_ne!(super::fleet_shield_tuning_hash(&shield), original);
        shield.multi_face_wake_multiplier = None;
        shield.detection_buffer_frames = Some(3);
        assert_ne!(super::fleet_shield_tuning_hash(&shield), original);
        shield.detection_buffer_frames = None;
        shield.look_away_notifications_enabled = Some(false);
        assert_ne!(super::fleet_shield_tuning_hash(&shield), original);
        shield.look_away_notifications_enabled = None;
        shield.multiple_faces_notifications_enabled = Some(false);
        assert_ne!(super::fleet_shield_tuning_hash(&shield), original);
        shield.multiple_faces_notifications_enabled = None;
        shield.phone_notifications_enabled = Some(false);
        assert_ne!(super::fleet_shield_tuning_hash(&shield), original);
        shield.phone_notifications_enabled = None;
        shield.fleet_notification_limit = Some(1);
        assert_ne!(super::fleet_shield_tuning_hash(&shield), original);
        shield.fleet_notification_limit = None;
        shield.fleet_notification_window_seconds = Some(120);
        assert_ne!(super::fleet_shield_tuning_hash(&shield), original);
        shield.fleet_notification_window_seconds = None;
        shield.gaze_detection_enabled = Some(false);
        assert_ne!(super::fleet_shield_tuning_hash(&shield), original);
        shield.gaze_detection_enabled = None;
        shield.anti_peeping_enabled = Some(false);
        assert_ne!(super::fleet_shield_tuning_hash(&shield), original);
        shield.anti_peeping_enabled = None;
        shield.camera_hunter_enabled = Some(false);
        assert_ne!(super::fleet_shield_tuning_hash(&shield), original);
    }

    #[test]
    fn stored_shield_settings_keep_independent_notification_and_blur_values() {
        let shield = crate::settings::PrivacyShieldSettings {
            look_away_delay_seconds: Some(12),
            gaze_detection_enabled: Some(false),
            anti_peeping_enabled: Some(true),
            camera_hunter_enabled: Some(true),
            look_away_notifications_enabled: Some(false),
            multiple_faces_notifications_enabled: Some(true),
            phone_notifications_enabled: Some(true),
            wake_delay_seconds: Some(150),
            device_wake_multiplier: Some(5.0),
            multi_face_wake_multiplier: Some(5.0),
            detection_buffer_frames: Some(2),
            fleet_notification_limit: Some(0),
            fleet_notification_window_seconds: Some(60),
            ..Default::default()
        };
        let stored = super::fleet_shield_stored_settings(&shield);
        assert_eq!(stored.look_away_delay_seconds, Some(12));
        assert_eq!(stored.gaze_detection_enabled, Some(false));
        assert_eq!(stored.look_away_notifications_enabled, Some(false));
        assert_eq!(stored.anti_peeping_enabled, Some(true));
        assert_eq!(stored.multiple_faces_notifications_enabled, Some(true));
        assert_eq!(stored.camera_hunter_enabled, Some(true));
        assert_eq!(stored.phone_notifications_enabled, Some(true));
        assert_eq!(stored.fleet_notification_limit, Some(0));
        assert_eq!(stored.fleet_notification_window_seconds, Some(60));
        let mut invalid = shield.clone();
        invalid.wake_delay_seconds = Some(1);
        let partial = super::fleet_shield_stored_settings(&invalid);
        assert_eq!(partial.wake_delay_seconds, None);
        assert_eq!(partial.phone_notifications_enabled, Some(true));
        let state = crate::settings::FleetShieldDesiredState {
            enabled: true,
            mode: "blur_notify".into(),
            revision: 1,
            updated_at: String::new(),
            command_id: None,
        };
        let params = super::fleet_shield_start_params(&state, &shield).unwrap();
        assert_eq!(params["CheckGaze"], "true");
        assert_eq!(params["BlurGaze"], "false");
        assert_eq!(params["CheckFaces"], "true");
        assert_eq!(params["BlurFaces"], "true");
        assert_eq!(params["CheckPhone"], "true");
        assert_eq!(params["BlurPhone"], "true");
    }

    #[test]
    fn unreadable_native_shield_status_is_not_stopped() {
        assert!(super::fleet_shield_running_state(&json!({"error": true})).is_err());
        assert!(super::fleet_shield_running_state(&json!({})).is_err());
        assert!(!super::fleet_shield_running_state(&json!({"running": false})).unwrap());
    }

    #[test]
    fn newer_stop_or_policy_epoch_supersedes_in_flight_start() {
        let start = crate::settings::FleetShieldDesiredState {
            enabled: true,
            mode: "blur_notify".into(),
            revision: 10,
            updated_at: "2026-10-29T00:00:00Z".into(),
            command_id: Some("start-10".into()),
        };
        assert!(super::fleet_shield_intent_matches(
            &start,
            Some(&start),
            Some(4),
            Some(4),
            "hash",
            "hash"
        ));
        let stop = crate::settings::FleetShieldDesiredState {
            enabled: false,
            revision: 11,
            command_id: Some("stop-11".into()),
            ..start.clone()
        };
        assert!(!super::fleet_shield_intent_matches(
            &start,
            Some(&stop),
            Some(4),
            Some(4),
            "hash",
            "hash"
        ));
        assert!(!super::fleet_shield_intent_matches(
            &start,
            Some(&start),
            Some(4),
            Some(5),
            "hash",
            "hash"
        ));
        assert!(!super::fleet_shield_intent_matches(
            &start,
            Some(&start),
            Some(4),
            Some(4),
            "hash",
            "new-hash"
        ));
        assert!(!super::fleet_shield_intent_matches(
            &start,
            None,
            Some(4),
            Some(4),
            "hash",
            "hash"
        ));
    }

    #[test]
    fn native_option_bridge_requires_complete_closed_running_process_sample() {
        let native = serde_json::json!({ "activeMode": "blur_notify", "cameraIndex": 0, "nativeOptions": {
            "checkGaze": true, "checkFaces": true, "checkPhone": true,
            "blurGaze": true, "blurFaces": false, "blurPhone": false,
            "captureOnDevice": false, "captureOnMultiFace": false, "fleetVideoOnly": true,
            "modelLevel": "medium", "confidence": 0.5, "overlayOpacity": 200,
            "wakeDelayMs": 150, "deviceWakeMultiplier": 5.0,
            "lookAwayDelaySeconds": 10,
            "multiFaceWakeMultiplier": 5.0, "bufferFrames": 2, "captureSpeed": 1,
        }});
        assert!(super::fleet_shield_native_options(&native, true).is_some());
        assert!(super::fleet_shield_native_options(&native, false).is_none());
        let state = crate::settings::FleetShieldDesiredState {
            enabled: true,
            mode: "blur_notify".into(),
            revision: 1,
            updated_at: String::new(),
            command_id: None,
        };
        let shield = crate::settings::PrivacyShieldSettings {
            anti_peeping_enabled: Some(false),
            camera_hunter_enabled: Some(false),
            ..Default::default()
        };
        let params = super::fleet_shield_start_params(&state, &shield).unwrap();
        assert!(super::fleet_shield_launch_matches(&native, &state, &params));
        let mut capture_params = params.clone();
        capture_params.insert("CaptureOnDevice".into(), "true".into());
        let mut capture_native = native.clone();
        capture_native["nativeOptions"]["captureOnDevice"] = serde_json::json!(true);
        capture_native["nativeOptions"]
            .as_object_mut()
            .unwrap()
            .remove("fleetVideoOnly");
        assert!(!super::fleet_shield_launch_matches(
            &capture_native,
            &state,
            &capture_params
        ));
        capture_native["nativeOptions"]["fleetVideoOnly"] = serde_json::json!(true);
        assert!(super::fleet_shield_launch_matches(
            &capture_native,
            &state,
            &capture_params
        ));
        let mut old_detector = native.clone();
        old_detector["nativeOptions"]
            .as_object_mut()
            .unwrap()
            .remove("lookAwayDelaySeconds");
        assert!(!super::fleet_shield_launch_matches(
            &old_detector,
            &state,
            &params
        ));
        let mut changed_camera = native.clone();
        changed_camera["cameraIndex"] = serde_json::json!(2);
        assert!(!super::fleet_shield_launch_matches(
            &changed_camera,
            &state,
            &params
        ));
        let mut mismatched = native.clone();
        mismatched["nativeOptions"]["blurGaze"] = serde_json::json!(false);
        assert!(!super::fleet_shield_launch_matches(
            &mismatched,
            &state,
            &params
        ));
        mismatched = native.clone();
        mismatched["activeMode"] = serde_json::json!("notify_only");
        assert!(!super::fleet_shield_launch_matches(
            &mismatched,
            &state,
            &params
        ));
        let mut leaked = native.clone();
        leaked["nativeOptions"]["commandLine"] = serde_json::json!("private path");
        assert!(super::fleet_shield_native_options(&leaked, true).is_none());
        let mut missing = native;
        missing["nativeOptions"]
            .as_object_mut()
            .unwrap()
            .remove("checkGaze");
        assert!(super::fleet_shield_native_options(&missing, true).is_none());
    }

    #[test]
    fn native_fleet_supervisor_rejects_unknown_shield_modes() {
        let state = crate::settings::FleetShieldDesiredState {
            enabled: true,
            mode: "not-a-mode".to_string(),
            revision: 9,
            updated_at: "2026-09-15T10:00:00Z".to_string(),
            command_id: None,
        };
        assert!(super::fleet_shield_start_params(
            &state,
            &crate::settings::PrivacyShieldSettings::default(),
        )
        .is_err());
    }

    #[test]
    fn native_fleet_supervisor_honours_blur_notify_when_tuning_has_not_arrived() {
        let state = crate::settings::FleetShieldDesiredState {
            enabled: true,
            mode: "blur_notify".to_string(),
            revision: 9,
            updated_at: "2026-09-16T10:00:00Z".to_string(),
            command_id: Some("command-9".to_string()),
        };
        let params = super::fleet_shield_start_params(
            &state,
            &crate::settings::PrivacyShieldSettings::default(),
        )
        .unwrap();
        assert_eq!(params["BlurGaze"], "true");
        assert_eq!(params["BlurFaces"], "true");
        assert_eq!(params["BlurPhone"], "true");
    }

    #[test]
    fn local_shield_readback_reports_both_edges_without_poll_spam() {
        let mut reported = std::collections::BTreeSet::new();
        reported.insert(":stopped".to_string());
        super::reconcile_fleet_shield_local_observation_keys(&mut reported, "stopped");
        assert_eq!(
            reported,
            std::collections::BTreeSet::from([":stopped".to_string()])
        );
        super::reconcile_fleet_shield_local_observation_keys(
            &mut reported,
            "running_local_session",
        );
        reported.insert(":running_local_session".to_string());
        assert_eq!(
            reported,
            std::collections::BTreeSet::from([":running_local_session".to_string()])
        );
        super::reconcile_fleet_shield_local_observation_keys(&mut reported, "stopped");
        reported.insert(":stopped".to_string());
        assert_eq!(
            reported,
            std::collections::BTreeSet::from([":stopped".to_string()])
        );
    }

    #[test]
    fn exhausted_quota_stops_owned_once_and_never_restarts_on_later_ticks() {
        use super::ShieldQuotaAction::*;
        assert_eq!(super::shield_quota_action(true, true, true), StopOwned);
        assert_eq!(super::shield_quota_action(true, false, false), Block);
        assert_eq!(super::shield_quota_action(true, false, false), Block);
        assert_eq!(
            super::shield_quota_action(true, true, false),
            PreserveUnowned
        );
        assert_eq!(super::shield_quota_action(false, false, false), Continue);
    }

    #[test]
    fn fleet_on_reconfigures_a_running_local_session_before_claiming_it() {
        assert!(super::fleet_shield_requires_takeover(true, true, false));
        assert!(!super::fleet_shield_requires_takeover(true, true, true));
        assert!(!super::fleet_shield_requires_takeover(false, true, false));
        assert!(!super::fleet_shield_requires_takeover(true, false, false));
    }

    #[test]
    fn applied_fleet_stop_does_not_stop_a_later_local_session() {
        let state = crate::settings::FleetShieldDesiredState {
            enabled: false,
            mode: "notify_only".to_string(),
            revision: 12,
            updated_at: "2026-09-25T10:00:00Z".to_string(),
            command_id: Some("stop-12".to_string()),
        };

        let first_application = super::fleet_shield_requires_reconfiguration(None, None, &state);
        assert!(super::fleet_shield_should_apply_stop(
            true,
            &state,
            false,
            first_application
        ));

        let repeated_tick = super::fleet_shield_requires_reconfiguration(
            Some(state.revision),
            state.command_id.as_deref(),
            &state,
        );
        assert!(!super::fleet_shield_should_apply_stop(
            true,
            &state,
            false,
            repeated_tick
        ));
        assert!(!super::fleet_shield_should_apply_stop(
            false,
            &state,
            false,
            first_application
        ));
    }

    #[test]
    fn organization_off_default_keeps_a_local_shield_session_running() {
        let state = crate::settings::FleetShieldDesiredState {
            enabled: false,
            mode: "notify_only".to_string(),
            revision: 13,
            updated_at: "2026-09-25T10:00:00Z".to_string(),
            command_id: None,
        };

        assert!(!super::fleet_shield_should_apply_stop(
            true, &state, false, true
        ));
        assert!(super::fleet_shield_should_apply_stop(
            true, &state, true, true
        ));
    }

    #[test]
    fn native_fleet_supervisor_requires_command_identity_after_revision_replay() {
        let state = crate::settings::FleetShieldDesiredState {
            enabled: true,
            mode: "notify_only".to_string(),
            revision: 10,
            updated_at: "2026-09-15T10:00:00Z".to_string(),
            command_id: Some("command-10".to_string()),
        };
        assert!(super::fleet_shield_requires_reconfiguration(
            Some(9),
            Some("command-9"),
            &state
        ));
        assert!(!super::fleet_shield_requires_reconfiguration(
            Some(10),
            Some("command-10"),
            &state
        ));
        assert!(super::fleet_shield_requires_reconfiguration(
            Some(10),
            Some("pre-reset-command"),
            &state
        ));
        assert!(super::fleet_shield_requires_reconfiguration(
            Some(10),
            None,
            &state
        ));
    }

    #[test]
    fn fleet_operations_use_the_explicit_service_gate_but_status_is_read_only() {
        let source = include_str!("fleet_agent.rs").replace("\r\n", "\n");
        let service_gate = ["require_service_feature(\"", "fleet\")"].concat();
        let obsolete_gate = ["require", "_paid(\"fleet agent\")"].concat();
        assert_eq!(
            source.matches(&service_gate).count(),
            15,
            "Fleet mutations (including the five recovery operations: pin operator key, stage, handoff, finish, resume, and the dispatch toggle) require the service gate; machine-scoped status, Shield desired-state reads, and Shield read-back receipts deliberately do not"
        );
        let repair_start = source
            .find("pub async fn fleet_repair_machine_trust")
            .expect("machine trust repair command");
        let repair_end = source[repair_start..]
            .find("\n}\n")
            .map(|offset| repair_start + offset)
            .expect("machine trust repair end");
        assert!(source[repair_start..repair_end].contains(&service_gate));
        let status_start = source
            .find("pub async fn fleet_status")
            .expect("fleet_status command");
        let status_end = source[status_start..]
            .find("\n}\n")
            .map(|offset| status_start + offset)
            .expect("fleet_status end");
        assert!(
            !source[status_start..status_end].contains(&service_gate),
            "the link-status bridge must remain readable without a per-user Fleet setting"
        );
        let shield_status_start = source
            .find("pub async fn fleet_report_privacy_shield_status")
            .expect("privacy-shield status bridge");
        let shield_status_end = source[shield_status_start..]
            .find("\n}\n")
            .map(|offset| shield_status_start + offset)
            .expect("privacy-shield status bridge end");
        assert!(
            !source[shield_status_start..shield_status_end].contains(&service_gate),
            "Shield device read-back must not be blocked by a stale per-user Fleet cache"
        );
        assert!(!source.contains(&obsolete_gate));
    }

    #[test]
    fn startup_and_periodic_fleet_paths_require_the_service_feature() {
        let source = include_str!("lib.rs");
        let fleet_check = ["require_service_feature(\"", "fleet\")"].concat();
        assert_eq!(
            source.matches(&fleet_check).count(),
            2,
            "startup auto-connect and periodic apply must both stop without active Fleet service"
        );
    }

    #[test]
    fn fleet_server_url_repairs_a_single_accidental_extra_slash() {
        assert_eq!(
            super::normalize_fleet_server_url(" http:///10.10.111.145:8787/ ").unwrap(),
            "http://10.10.111.145:8787"
        );
        assert_eq!(
            super::normalize_fleet_server_url("https://fleet.example.internal").unwrap(),
            "https://fleet.example.internal"
        );
    }

    #[test]
    fn fleet_server_url_rejects_non_origin_addresses() {
        for raw in [
            "",
            "ftp://fleet.example.internal",
            "http://fleet.example.internal/api",
            "http://user@fleet.example.internal",
            "http://fleet.example.internal?next=elsewhere",
        ] {
            assert!(super::normalize_fleet_server_url(raw).is_err(), "{raw}");
        }
    }


    #[test]
    fn required_device_alerts_need_fleet_and_the_signed_master_policy() {
        let mut settings = crate::settings::create_default_settings();
        assert!(!super::should_report_required_device_alert(&settings));

        settings.app.fleet.enabled = true;
        assert!(!super::should_report_required_device_alert(&settings));

        settings.ideal.security.require_all_device_alerts_in_fleet = true;
        assert!(super::should_report_required_device_alert(&settings));
    }

    fn remote_update(
        catalog_id: &str,
        payload: serde_json::Value,
    ) -> super::RemoteCommandStateUpdate {
        super::RemoteCommandStateUpdate {
            command_id: "cmd-test".to_string(),
            catalog_id: catalog_id.to_string(),
            payload,
        }
    }

    #[test]
    fn fleet_privacy_toggle_updates_ideal_and_current_together() {
        let patch = super::remote_command_settings_patch(&remote_update(
            "privacy.telemetry.disable",
            json!({}),
        ))
        .expect("telemetry is a supported remote toggle");

        assert_eq!(
            patch["ideal"]["privacy"]["telemetry"]["windowsDisabled"],
            false
        );
        assert_eq!(
            patch["current"]["privacy"]["telemetry"]["windowsDisabled"],
            false
        );

        let enabled = super::remote_command_settings_patch(&remote_update(
            "privacy.telemetry.enable",
            json!({}),
        ))
        .unwrap();
        assert_eq!(
            enabled["ideal"]["privacy"]["telemetry"]["windowsDisabled"],
            true
        );
        assert_eq!(
            enabled["current"]["privacy"]["telemetry"]["windowsDisabled"],
            true
        );
    }

    #[test]
    fn fleet_capability_and_inverted_defender_semantics_are_mirrored() {
        let capability = super::remote_command_settings_patch(&remote_update(
            "capability.set",
            json!({ "Capability": "microphone", "Access": "Deny" }),
        ))
        .unwrap();
        assert_eq!(
            capability["ideal"]["privacy"]["appCapabilities"]["microphone"],
            "Deny"
        );
        assert_eq!(
            capability["current"]["privacy"]["appCapabilities"]["microphone"],
            "Deny"
        );

        let defender =
            super::remote_command_settings_patch(&remote_update("defender.enable", json!({})))
                .unwrap();
        assert_eq!(
            defender["ideal"]["tweaks"]["security"]["defenderDisabled"],
            false
        );
        assert_eq!(
            defender["current"]["tweaks"]["security"]["defenderDisabled"],
            false
        );
        // Fleet cannot switch Defender off, so there is nothing to mirror.
        assert!(super::remote_command_settings_patch(&remote_update(
            "defender.disable",
            json!({})
        ))
        .is_none());
    }

    #[test]
    fn remote_patch_merge_keeps_the_latest_command_state() {
        let mut merged = json!({});
        let enabled = super::remote_command_settings_patch(&remote_update(
            "usb.writeprotect.enable",
            json!({}),
        ))
        .unwrap();
        let disabled = super::remote_command_settings_patch(&remote_update(
            "usb.writeprotect.disable",
            json!({}),
        ))
        .unwrap();
        super::merge_remote_patch(&mut merged, &enabled);
        super::merge_remote_patch(&mut merged, &disabled);

        assert_eq!(
            merged["ideal"]["tweaks"]["security"]["usbWriteProtect"],
            false
        );
        assert_eq!(
            merged["current"]["tweaks"]["security"]["usbWriteProtect"],
            false
        );
        assert!(
            super::remote_command_settings_patch(&remote_update("status.read", json!({})))
                .is_none()
        );
    }

    #[test]
    fn fleet_screen_capture_commands_update_the_privacy_toggle() {
        let started = super::remote_command_settings_patch(&remote_update(
            "monitoring.screen_capture.start",
            json!({}),
        ))
        .expect("screen-capture start must be mirrored locally");
        assert_eq!(
            started["ideal"]["privacy"]["screenCapture"]["detectionEnabled"],
            true
        );
        assert_eq!(
            started["current"]["privacy"]["screenCapture"]["detectionEnabled"],
            true
        );

        let stopped = super::remote_command_settings_patch(&remote_update(
            "monitoring.screen_capture.stop",
            json!({}),
        ))
        .expect("screen-capture stop must be mirrored locally");
        assert_eq!(
            stopped["ideal"]["privacy"]["screenCapture"]["detectionEnabled"],
            false
        );
        assert_eq!(
            stopped["current"]["privacy"]["screenCapture"]["detectionEnabled"],
            false
        );
    }

    #[test]
    fn posture_snapshot_filters_sensitive_paths() {
        assert!(super::should_report_preference_path(
            "privacy.telemetry.windowsDisabled"
        ));
        assert!(!super::should_report_preference_path(
            "privacy.startupPin.realHash"
        ));
        assert!(!super::should_report_preference_path(
            "privacy.coercionPhrase.phrases"
        ));
        assert!(!super::should_report_preference_path(
            "app.fleet.signingKeyPub"
        ));
    }

    /// Transport-error strings from dispatch_paid_command must be classified
    /// as TransportFailure. Semantic Pro errors ([pro:...]) and policy errors
    /// (no key, bad sig) must NOT be classified as transport.
    #[test]
    fn is_transport_err_classifies_correctly() {
        // Transport failures — these increment fail_streak and latch pro_unreachable.
        assert!(
            super::is_transport_err("Pro transport error: pipe is being closed (os error 232)"),
            "stale-pipe transport error must be classified as transport"
        );
        assert!(
            super::is_transport_err("Pro spawn failed after transport error: access denied"),
            "spawn failure must be classified as transport"
        );
        assert!(
            super::is_transport_err("Pro response timeout"),
            "timeout must be classified as transport"
        );
        assert!(
            super::is_transport_err("Pro reader exited before responding"),
            "reader-exit must be classified as transport"
        );
        assert!(
            super::is_transport_err("PRO_NOT_INSTALLED:WinCommander Pro is not installed."),
            "pro-not-installed must be classified as transport (Pro unreachable)"
        );

        // Policy/application errors — Pro IS reachable; must NOT be transport.
        assert!(
            !super::is_transport_err("cannot apply fleet policy: no pinned fleet signing key"),
            "no-key policy error must NOT be classified as transport"
        );
        assert!(
            !super::is_transport_err("config push signature verification failed"),
            "signature verification failure must NOT be classified as transport"
        );
        assert!(
            !super::is_transport_err("[pro:fleet] device not enrolled"),
            "semantic Pro error must NOT be classified as transport"
        );
    }

    fn shield_transaction_fixture() -> crate::settings::ShieldPolicyTransaction {
        crate::settings::ShieldPolicyTransaction {
            epoch_version: 44,
            epoch_signature_hash: "a".repeat(64),
            resolution_revision: 2,
            shield_revision: 7,
            attempt_id: uuid::Uuid::new_v4().to_string(),
            was_running: true,
            was_fleet_owned: false,
            owner_session_id: Some(1),
            pre_pause_mode: Some("notify_only".into()),
            pre_pause_camera_index: Some(2),
            pre_pause_native_options: None,
            local_stop_requested: false,
            attempt_count: 1,
            retry_not_before_ms: 0,
            expected_hash: "candidate".into(),
            last_stage: Some(wincmd_shared::fleet::ShieldPolicyProgressStage::Paused),
        }
    }

    #[test]
    fn shield_crash_checkpoints_never_resume_an_old_epoch_as_current() {
        use super::ShieldRecoveryCheckpoint as Checkpoint;
        assert_eq!(
            super::shield_recovery_checkpoint(44, 43),
            Checkpoint::BeforeCommit
        );
        assert_eq!(
            super::shield_recovery_checkpoint(44, 44),
            Checkpoint::Committed
        );
        assert_eq!(
            super::shield_recovery_checkpoint(44, 45),
            Checkpoint::Superseded
        );
    }

    #[test]
    fn shield_session_guard_rejects_second_or_disconnected_user_session() {
        assert!(super::single_shield_session_matches(5, &[5]));
        assert!(!super::single_shield_session_matches(5, &[5, 8]));
        assert!(!super::single_shield_session_matches(5, &[8]));
        assert!(!super::single_shield_session_matches(0, &[0]));
        assert!(!super::single_shield_session_matches(5, &[]));
    }

    #[test]
    fn newer_stop_or_local_stop_supersedes_paused_or_restarting_policy() {
        let mut transaction = shield_transaction_fixture();
        let mut state = crate::settings::FleetShieldDesiredState {
            enabled: true,
            mode: "notify_only".into(),
            revision: 7,
            updated_at: "2026-10-29T00:00:00Z".into(),
            command_id: None,
        };
        assert!(!super::shield_policy_intent_is_superseded(
            &transaction,
            Some(&state)
        ));
        state.revision = 8;
        state.enabled = false;
        assert!(super::shield_policy_intent_is_superseded(
            &transaction,
            Some(&state)
        ));
        transaction.last_stage = Some(wincmd_shared::fleet::ShieldPolicyProgressStage::Restarting);
        assert!(super::shield_policy_intent_is_superseded(
            &transaction,
            Some(&state)
        ));
        state.revision = 7;
        state.enabled = true;
        transaction.local_stop_requested = true;
        assert!(super::shield_policy_intent_is_superseded(
            &transaction,
            Some(&state)
        ));
        transaction.local_stop_requested = false;
        state.enabled = false;
        assert!(!super::shield_policy_intent_is_superseded(
            &transaction,
            Some(&state)
        ));
        state.command_id = Some("explicit-stop".into());
        assert!(super::shield_policy_intent_is_superseded(
            &transaction,
            Some(&state)
        ));
        state.command_id = None;
        transaction.shield_revision = 0;
        assert!(!super::shield_policy_intent_is_superseded(
            &transaction,
            None
        ));
    }

    #[test]
    fn failed_policy_retry_is_bounded_and_delayed() {
        let mut transaction = shield_transaction_fixture();
        transaction.last_stage = Some(wincmd_shared::fleet::ShieldPolicyProgressStage::Failed);
        transaction.retry_not_before_ms = chrono::Utc::now().timestamp_millis() + 60_000;
        assert!(!super::shield_retry_is_due(&transaction));
        transaction.retry_not_before_ms = 0;
        assert!(super::shield_retry_is_due(&transaction));
        transaction.attempt_count = 3;
        assert!(!super::shield_retry_is_due(&transaction));
    }

    #[test]
    fn local_restart_preserves_mode_and_switches_while_applying_signed_tuning() {
        let native: wincmd_shared::fleet::ShieldNativeOptions = serde_json::from_value(json!({
            "checkGaze": false, "checkFaces": true, "checkPhone": true,
            "blurGaze": false, "blurFaces": false, "blurPhone": false,
            "captureOnDevice": true, "captureOnMultiFace": false,
            "modelLevel": "medium", "confidence": 0.5, "overlayOpacity": 200,
            "wakeDelayMs": 150, "deviceWakeMultiplier": 5.0,
            "multiFaceWakeMultiplier": 5.0, "bufferFrames": 2, "captureSpeed": 1
        }))
        .unwrap();
        let mut shield = crate::settings::PrivacyShieldSettings {
            wake_delay_seconds: Some(240),
            ..Default::default()
        };
        let params =
            super::local_shield_restart_params("notify_only", 2, &native, &shield, None, None)
                .unwrap();
        assert_eq!(params["Camera"], "2");
        assert_eq!(params["Mode"], "notify_only");
        assert_eq!(params["CheckGaze"], "false");
        assert_eq!(params["CaptureOnDevice"], "true");
        assert_eq!(params["WakeDelayMs"], "240");
        assert_eq!(params["BlurGaze"], "false");
        assert_eq!(params["LookAwayDelaySeconds"], "0");
        shield.look_away_delay_seconds = Some(25); // stale Fleet setting after de-target
        assert_eq!(
            super::local_shield_restart_params("notify_only", 2, &native, &shield, Some(3), None)
                .unwrap()["LookAwayDelaySeconds"],
            "3"
        );
        assert_eq!(
            super::local_shield_restart_params(
                "notify_only",
                2,
                &native,
                &shield,
                Some(3),
                Some(10)
            )
            .unwrap()["LookAwayDelaySeconds"],
            "10"
        );
        let mut managed_native = native.clone();
        managed_native.fleet_video_only = Some(true);
        shield.capture_on_device = Some(false);
        let restored = super::local_shield_restart_params(
            "notify_only",
            2,
            &managed_native,
            &shield,
            Some(3),
            None,
        )
        .unwrap();
        assert_eq!(restored["CaptureOnDevice"], "false");
    }

    #[test]
    fn look_away_delay_uses_verified_policy_scope() {
        let mut settings = crate::settings::create_default_settings();
        assert_eq!(
            super::effective_shield_look_away_delay(&settings, None).unwrap(),
            0
        );
        assert_eq!(
            super::effective_shield_look_away_delay(&settings, Some(10)).unwrap(),
            10
        );
        settings
            .ideal
            .privacy
            .privacy_shield
            .look_away_delay_seconds = Some(25);
        settings.app.local_privacy_shield_look_away_delay_seconds = Some(3);
        assert_eq!(
            super::effective_shield_look_away_delay(&settings, Some(25)).unwrap(),
            25
        );
        assert_eq!(
            super::effective_shield_look_away_delay(&settings, None).unwrap(),
            3
        );
        settings
            .ideal
            .privacy
            .privacy_shield
            .look_away_delay_seconds = Some(301);
        assert!(super::effective_shield_look_away_delay(&settings, Some(301)).is_err());
        assert_eq!(
            super::effective_shield_look_away_delay(&settings, None).unwrap(),
            3
        );
    }

}

#[cfg(test)]
mod fleet_connect_v2_tests {
    use super::*;

    /// The trust bridge slot and its error code are process-wide.
    static GLOBAL_TRUST_STATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());


    #[test]
    fn plain_http_is_rejected_with_an_actionable_https_hint() {
        for url in ["http://fleet.example.test:9443", "http://10.0.0.5:8787"] {
            let origin = normalize_fleet_server_url(url).unwrap();
            let error = require_secure_fleet_origin(&origin).unwrap_err();
            assert!(error.contains("requires an https:// address"), "{error}");
            assert!(error.contains("Change http:// to https://"), "{error}");
        }
        // The security rule is unchanged: only https origins pass.
        let secure = normalize_fleet_server_url("https://test-linux.leo-ordinal.ts.net:9443").unwrap();
        assert_eq!(secure, "https://test-linux.leo-ordinal.ts.net:9443");
        assert!(require_secure_fleet_origin(&secure).is_ok());
        // A mistyped `http:///` stays http after repair and is still rejected.
        let repaired = normalize_fleet_server_url("http:///fleet.example.test").unwrap();
        assert!(require_secure_fleet_origin(&repaired).is_err());
    }

    #[test]
    fn service_rejections_map_to_fixed_operator_reasons() {
        let forbidden = |message: &str| {
            format!("service rejected request: forbidden ({message}) [operation 7]")
        };
        assert_eq!(
            shield_service_rejection_reason(&forbidden(
                "session-helper peer binary path is not on the allow-list"
            )),
            "peer_path_not_allowed"
        );
        assert_eq!(
            shield_service_rejection_reason(&forbidden(
                "session-helper peer is not in the active interactive session"
            )),
            "peer_wrong_session"
        );
        assert_eq!(
            shield_service_rejection_reason(&forbidden(
                "privileged verb requires SYSTEM/Admin caller"
            )),
            "elevation_required"
        );
        assert_eq!(shield_service_rejection_reason("service connect failed: x"), "n/a");
        assert_eq!(
            shield_service_rejection_reason(&forbidden("some private detail")),
            "other"
        );
    }

    /// One test owns the process-wide bridge slot, so these steps cannot race.
    #[tokio::test]
    async fn trust_bridge_is_superseded_only_by_an_attempt_that_owns_the_challenge() {
        let _serial = GLOBAL_TRUST_STATE.lock().await;
        let earlier = tokio::spawn(std::future::pending::<()>());
        let earlier_abort = earlier.abort_handle();
        register_trust_bridge(earlier.abort_handle());
        // The service never answered the newer attempt: the earlier challenge
        // is still pending, so its wait keeps running.
        supersede_trust_bridge(false);
        tokio::task::yield_now().await;
        assert!(!earlier_abort.is_finished());
        // A newer attempt that owns a fresh challenge supersedes it.
        supersede_trust_bridge(true);
        tokio::task::yield_now().await;
        assert!(earlier_abort.is_finished());
        // Registering a replacement aborts the one it replaces.
        let first = tokio::spawn(std::future::pending::<()>());
        let first_abort = first.abort_handle();
        register_trust_bridge(first.abort_handle());
        let second = tokio::spawn(std::future::pending::<()>());
        let second_abort = second.abort_handle();
        register_trust_bridge(second.abort_handle());
        tokio::task::yield_now().await;
        assert!(first_abort.is_finished() && !second_abort.is_finished());
        cancel_trust_bridge();
    }

    /// The repair wait is a separate task the caller awaits after the lease
    /// is released; starting it never blocks the connect, and a newer attempt
    /// ends it as "superseded" instead of leaving it holding anything.
    #[tokio::test]
    async fn spawned_trust_wait_is_cancellable_and_does_not_block_the_caller() {
        let _serial = GLOBAL_TRUST_STATE.lock().await;
        let started = std::time::Instant::now();
        let handle = spawn_trust_bridge(PendingTrust {
            device_id: "device".into(),
            signer_key: "key".into(),
            previous_trust: None,
            confirmed_identity_change: false,
            same_org_required: false,
        });
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        cancel_trust_bridge();
        assert!(handle.await.unwrap_err().is_cancelled());
    }

    fn trust(org: &str, device: &str, signer: &str, generation: &str) -> Value {
        serde_json::json!({"org_id": org, "device_id": device, "signer_key": signer,
            "enrollment_generation": generation})
    }

    #[test]
    fn stale_trust_repair_is_limited_to_the_same_device_and_signer() {
        let stored = trust("org-1", "device-1", "key-1", "gen-old");
        let prior = serde_json::json!({ "trust": stored, "origins": ["https://old.example"] });
        let no_hybrid = serde_json::json!({"trust": stored, "hybrid_trust": null});
        // Same device and signer, stale generation: replace exactly that record.
        assert_eq!(
            plan_trust_repair(&prior, "device-1", "key-1", &no_hybrid),
            Ok(TrustRepairKind::ReplaceStale(serde_json::json!({"trust": stored, "origins": ["https://old.example"]})))
        );
        // No record at all: provision as before.
        assert_eq!(
            plan_trust_repair(&serde_json::json!({"trust": null}), "device-1", "key-1", &Value::Null),
            Ok(TrustRepairKind::Provision)
        );
        // Different signer, different device, or no saved key: refused.
        assert!(plan_trust_repair(&prior, "device-1", "key-2", &no_hybrid).is_err());
        assert!(plan_trust_repair(&prior, "device-2", "key-1", &no_hybrid).is_err());
        assert!(plan_trust_repair(&prior, "device-1", "", &no_hybrid).is_err());
        // Hybrid trust present, or its state unreadable: refused.
        let hybrid = serde_json::json!({"trust": stored, "hybrid_trust": {"epoch": 1}});
        assert!(plan_trust_repair(&prior, "device-1", "key-1", &hybrid).is_err());
        assert!(plan_trust_repair(&prior, "device-1", "key-1", &Value::Null).is_err());
        // Incomplete service reply.
        assert!(plan_trust_repair(&serde_json::json!({}), "device-1", "key-1", &no_hybrid).is_err());
    }

    #[test]
    fn replacement_never_changes_device_signer_or_organization() {
        let previous = trust("org-1", "device-1", "key-1", "gen-old");
        assert!(
            repair_replacement_allowed(&previous, &trust("org-1", "device-1", "key-1", "gen-new"))
                .is_ok()
        );
        for other in [
            trust("org-2", "device-1", "key-1", "gen-new"),
            trust("org-1", "device-2", "key-1", "gen-new"),
            trust("org-1", "device-1", "key-2", "gen-new"),
        ] {
            let error = repair_replacement_allowed(&previous, &other).unwrap_err();
            assert_eq!(trust_bridge_error_code(&error), "replacement_refused");
        }
    }

    #[tokio::test]
    async fn cancelled_repair_confirmation_changes_nothing() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        // The repair command runs its whole change (begin_enrollment, settings
        // commit, agent configure) inside this closure; a refused
        // confirmation must never start it.
        let started = AtomicUsize::new(0);
        let change = || async {
            started.fetch_add(1, Ordering::SeqCst);
            Ok::<_, String>("changed")
        };
        let refused = run_after_confirmation(async { false }, change).await;
        assert_eq!(refused.unwrap_err(), "Machine trust repair was cancelled");
        assert_eq!(started.load(Ordering::SeqCst), 0);
        assert_eq!(run_after_confirmation(async { true }, change).await, Ok("changed"));
        assert_eq!(started.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn unconfirmed_replacement_is_refused_with_a_reportable_reason() {
        let old = trust("org-1", "device-1", "key-1", "gen-old");
        let new = trust("org-1", "device-1", "key-1", "gen-new");
        let error = service_enrollment_action(Some(&old), &new, false).unwrap_err();
        assert_eq!(trust_bridge_error_code(&error), "identity_change_unconfirmed");
        assert_eq!(
            service_enrollment_action(Some(&old), &new, true),
            Ok(Some("svc.fleet.replace_trust"))
        );
        // A stale proof carrying the generation the service already holds can
        // only re-bind origins; it can never replace anything.
        assert_eq!(service_enrollment_action(Some(&old), &old, true), Ok(None));
    }

    #[test]
    fn bridge_failures_are_recorded_with_a_closed_vocabulary() {
        let _serial = GLOBAL_TRUST_STATE.blocking_lock();
        for (text, code) in [
            (
                "A confirmed Fleet identity change is required to replace machine trust",
                "identity_change_unconfirmed",
            ),
            (
                "Fleet enrollment could not establish machine trust; retry after the agent connects",
                "proof_timeout",
            ),
            ("something with a private path C:/x", "other"),
        ] {
            assert_eq!(trust_bridge_error_code(text), code);
        }
        let attempt = TRUST_BRIDGE_ATTEMPT.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        record_trust_bridge_result(
            attempt,
            &Err("Fleet enrollment could not establish machine trust; retry".into()),
        );
        assert_eq!(trust_bridge_error(), Some("proof_timeout"));
        // A result from an older, superseded attempt never overwrites the slot.
        let newer = TRUST_BRIDGE_ATTEMPT.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        set_trust_bridge_error(None);
        record_trust_bridge_result(attempt, &Err(format!("{TRUST_REJECTED_PREFIX}binding_changed")));
        assert_eq!(trust_bridge_error(), None);
        record_trust_bridge_result(newer, &Err(format!("{TRUST_REJECTED_PREFIX}binding_changed")));
        assert_eq!(trust_bridge_error(), Some("binding_changed"));
        record_trust_bridge_result(newer, &Ok(()));
        assert_eq!(trust_bridge_error(), None);
    }

    #[test]
    fn service_trust_is_compared_with_the_agents_proof() {
        let held = |generation: &str| {
            serde_json::json!({"trust": trust("org-1", "device-1", "key-1", generation)})
        };
        let stored = held("gen-old");
        assert_eq!(trust_matches_agent_proof(&stored, &held("gen-old")), Some(true));
        assert_eq!(trust_matches_agent_proof(&stored, &held("gen-new")), Some(false));
        assert_eq!(
            trust_matches_agent_proof(&serde_json::json!({"trust": null}), &held("gen-old")),
            None
        );
        assert_eq!(
            trust_matches_agent_proof(&stored, &serde_json::json!({"trust": {"org_id": null}})),
            None
        );
    }

    #[test]
    fn handoff_mismatch_backs_off_exponentially_and_resets() {
        let mismatch: Result<(), String> = Err(SHIELD_HANDOFF_MISMATCH.into());
        let mut backoff = ShieldTickBackoff::default();
        let secs: Vec<u64> = (0..9)
            .map(|_| backoff.next_delay(&mismatch).as_secs())
            .collect();
        assert_eq!(secs, vec![10, 20, 40, 80, 160, 300, 300, 300, 300]);
        // A different error or success returns to the normal interval at once.
        assert_eq!(
            backoff.next_delay(&Err("service connect failed".into())).as_secs(),
            5
        );
        assert_eq!(backoff.next_delay(&mismatch).as_secs(), 10);
        assert_eq!(backoff.next_delay(&Ok(())).as_secs(), 5);
        backoff.next_delay(&mismatch);
        backoff.reset();
        assert_eq!(backoff.next_delay(&mismatch).as_secs(), 10);
    }

    #[tokio::test]
    async fn failing_service_still_reports_local_status_without_applying_policy() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let observed = AtomicUsize::new(0);
        let service_down = || async {
            Err::<(), String>("service rejected request: forbidden (peer path)".into())
        };
        let observe = || async {
            observed.fetch_add(1, Ordering::SeqCst);
            Ok(())
        };
        // Linked device: the status-only observation runs; the apply error is
        // still returned, so the tick is logged as deferred and backs off.
        let result = shield_tick_with(service_down(), true, observe).await;
        assert_eq!(
            result.unwrap_err(),
            "service rejected request: forbidden (peer path)"
        );
        assert_eq!(observed.load(Ordering::SeqCst), 1);
        // An unlinked profile reports nothing.
        let _ = shield_tick_with(service_down(), false, observe).await;
        assert_eq!(observed.load(Ordering::SeqCst), 1);
        // A healthy apply needs no extra observation.
        assert!(shield_tick_with(async { Ok(()) }, true, observe).await.is_ok());
        assert_eq!(observed.load(Ordering::SeqCst), 1);
        // A failing observation never masks the apply error.
        let result =
            shield_tick_with(service_down(), true, || async { Err("status".to_string()) }).await;
        assert!(result.unwrap_err().contains("forbidden"));
    }

    #[tokio::test]
    async fn status_only_observation_reports_one_session_only_and_acknowledges_nothing() {
        use std::sync::Mutex as StdMutex;
        let reports: StdMutex<Vec<&'static str>> = StdMutex::new(Vec::new());
        let read_running = || async { Ok(serde_json::json!({"running": true})) };
        // Single session: exactly the detector's own state is reported.
        status_only_observation_with(|| Ok(()), read_running(), |status| {
            reports.lock().unwrap().push(status)
        })
        .await
        .unwrap();
        assert_eq!(*reports.lock().unwrap(), vec!["running"]);
        // Two interactive sessions: nothing is read or reported, whichever
        // session's detector happens to be running.
        let read_called = std::sync::atomic::AtomicBool::new(false);
        let two_sessions = || Err::<(), String>(SHIELD_SESSION_UNCONFIRMED.to_string());
        let error = status_only_observation_with(
            two_sessions,
            async {
                read_called.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(serde_json::json!({"running": true}))
            },
            |status| reports.lock().unwrap().push(status),
        )
        .await
        .unwrap_err();
        assert_eq!(classify_shield_failure(&error), ShieldFailure::SessionUnconfirmed);
        assert!(!read_called.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(reports.lock().unwrap().len(), 1);
        // Unreadable native state reports nothing rather than a guess.
        assert!(status_only_observation_with(|| Ok(()), async { Ok(serde_json::json!({})) }, |status| {
            reports.lock().unwrap().push(status)
        })
        .await
        .is_err());
        assert_eq!(reports.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_session_conflict_skips_the_observation_without_logging_noise() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let observed = AtomicUsize::new(0);
        let observe = || async {
            observed.fetch_add(1, Ordering::SeqCst);
            Ok(())
        };
        let conflict = async { Err::<(), String>(SHIELD_SESSION_UNCONFIRMED.to_string()) };
        assert!(shield_tick_with(conflict, true, observe).await.is_err());
        assert_eq!(observed.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn shield_failures_are_classified_by_their_message() {
        assert_eq!(classify_shield_failure(SHIELD_HANDOFF_MISMATCH), ShieldFailure::HandoffMismatch);
        assert_eq!(classify_shield_failure(SHIELD_SESSION_UNCONFIRMED), ShieldFailure::SessionUnconfirmed);
        assert_eq!(classify_shield_failure("service connect failed"), ShieldFailure::Other);
    }

    #[test]
    fn only_a_fleet_bound_start_needs_one_session_and_the_refusal_is_plain() {
        let two_sessions = || Err::<(), String>(SHIELD_SESSION_UNCONFIRMED.to_string());
        assert_eq!(shield_start_session_check(LocalShieldStartProfile::Unbound, two_sessions), Ok(()));
        let message = shield_start_session_check(LocalShieldStartProfile::FleetBound(None), two_sessions).unwrap_err();
        assert!(message.starts_with("Fleet manages Privacy Shield") && !message.contains("confirmed Windows user session"));
        assert_eq!(
            shield_start_session_check(LocalShieldStartProfile::FleetBound(None), || Err("Shield Windows session enumeration is unavailable".into())),
            Err("Shield Windows session enumeration is unavailable".to_string())
        );
        assert_eq!(shield_start_session_check(LocalShieldStartProfile::FleetBound(None), || Ok(())), Ok(()));
    }

    #[test]
    fn replacement_prompt_names_old_and_new_origin_organization_device_and_enrollment() {
        let previous = trust("org-1", "device-1", "key-1", "df372735-aaaa-4aaa-8aaa-aaaaaaaaaaaa");
        let origins = serde_json::json!(["http://100.65.63.88:8787"]);
        let prompt = trust_change_prompt(
            &previous,
            Some(&origins),
            &["https://test-linux.leo-ordinal.ts.net:9443".to_string()],
        );
        for expected in [
            "http://100.65.63.88:8787",
            "https://test-linux.leo-ordinal.ts.net:9443",
            "org-1",
            "device-1",
            "df372735",
            "same organization (org-1)",
        ] {
            assert!(prompt.contains(expected), "{expected} missing from: {prompt}");
        }
        // Never the signing key.
        assert!(!prompt.contains("key-1"));
    }

    #[test]
    fn a_replacement_binds_only_the_confirmed_origin_not_the_mesh_environment() {
        let mesh = Some("https://mesh-a.example;https://mesh-b.example");
        assert_eq!(
            replacement_origins("https://fleet.example", mesh, true),
            vec!["https://fleet.example".to_string()]
        );
        assert_eq!(
            replacement_origins("https://fleet.example", mesh, false),
            vec![
                "https://fleet.example".to_string(),
                "https://mesh-a.example".to_string(),
                "https://mesh-b.example".to_string(),
            ]
        );
    }

    #[test]
    fn a_record_or_origin_changed_after_the_prompt_is_not_the_confirmed_expectation() {
        let stored = trust("org-1", "device-1", "key-1", "gen-old");
        let confirmed = replace_expectation(
            Some(&stored),
            Some(&serde_json::json!({"origins": ["https://old.example"]})),
        );
        let same = replace_expectation(
            Some(&stored),
            Some(&serde_json::json!({"origins": ["https://old.example"]})),
        );
        assert_eq!(confirmed, same);
        // Different origin set or different record: no longer what was shown.
        let moved_origin = replace_expectation(
            Some(&stored),
            Some(&serde_json::json!({"origins": ["https://other.example"]})),
        );
        assert_ne!(confirmed, moved_origin);
        let changed_org = replace_expectation(
            Some(&trust("org-2", "device-1", "key-1", "gen-old")),
            Some(&serde_json::json!({"origins": ["https://old.example"]})),
        );
        assert_ne!(confirmed, changed_org);
        // A proof from another organization is refused before anything changes.
        assert!(repair_replacement_allowed(&stored, &trust("org-2", "device-1", "key-1", "gen-new")).is_err());
    }

    #[test]
    fn service_refusals_become_closed_codes_and_only_waiting_ones_retry() {
        let rejected = |code: &str| {
            format!("service rejected request: fleet_policy_rejected ({code}) [operation 9]")
        };
        assert_eq!(service_trust_rejection(&rejected("binding_changed")), Some("binding_changed"));
        assert_eq!(service_trust_rejection(&rejected("generation_must_change")), Some("generation_must_change"));
        assert_eq!(service_trust_rejection(&rejected("something_new")), Some("service_rejected"));
        assert_eq!(service_trust_rejection("service connect failed: pipe"), None);
        assert!(FINAL_TRUST_REJECTIONS.contains(&"binding_changed"));
        assert!(!FINAL_TRUST_REJECTIONS.contains(&"invalid_proof"));
        for code in SERVICE_TRUST_REJECTIONS {
            assert_eq!(
                trust_bridge_error_code(&format!("{TRUST_REJECTED_PREFIX}{code}")),
                code
            );
        }
    }

    #[test]
    fn dispatch_changes_are_registered_as_destructive_for_the_cli() {
        for name in ["fleet_set_dispatch", "fleet_repair_machine_trust"] {
            assert!(crate::authz::action_for(name).is_some(), "{name}");
        }
    }

    #[test]
    fn status_only_observation_is_bounded_and_never_an_acknowledgement() {
        assert_eq!(
            local_observation_status(&serde_json::json!({"running": true})),
            Ok("running")
        );
        assert_eq!(
            local_observation_status(&serde_json::json!({"running": false})),
            Ok("stopped")
        );
        let camera = serde_json::json!({"running": false, "cameraAvailable": false,
            "cameraStatus": "camera_busy"});
        let status = local_observation_status(&camera).unwrap();
        // Only closed local-state words, never a desired-state acknowledgement.
        assert!(!["received", "applying", "started"].contains(&status));
        // Unknown native state is an error, never guessed.
        assert!(local_observation_status(&serde_json::json!({})).is_err());
        assert!(local_observation_status(&serde_json::json!({"error": true})).is_err());
    }

    #[test]
    fn restart_forgets_only_local_observation_keys() {
        let mut reported = std::collections::BTreeSet::new();
        reported.insert(fleet_shield_report_key(None, "running"));
        reported.insert(fleet_shield_report_key(None, "stopped"));
        reported.insert(fleet_shield_report_key(Some("cmd-1"), "received"));
        forget_local_observations(&mut reported);
        assert_eq!(
            reported.into_iter().collect::<Vec<_>>(),
            vec![fleet_shield_report_key(Some("cmd-1"), "received")]
        );
    }

    #[test]
    fn dispatch_toggle_needs_a_link_and_a_key_only_to_enable() {
        let mut settings = crate::settings::create_default_settings();
        assert!(dispatch_change_precheck(&settings, false).is_err());
        settings.app.fleet.enabled = true;
        settings.app.fleet.server_url = "https://fleet.example.test".into();
        let no_key = dispatch_change_precheck(&settings, true).unwrap_err();
        assert!(no_key.contains("signing key"));
        assert!(dispatch_change_precheck(&settings, false).is_ok());
        settings.app.fleet.signing_key_pub = "key".into();
        assert!(dispatch_change_precheck(&settings, true).is_ok());
    }

    #[test]
    fn every_deferral_that_only_adoption_or_repair_clears_backs_off() {
        for reason in [
            SHIELD_EPOCH_NOT_ADOPTED,
            SHIELD_EPOCH_MISSING,
            SHIELD_POLICY_UNAVAILABLE,
            SHIELD_HANDOFF_MISMATCH,
        ] {
            let failing: Result<(), String> = Err(reason.into());
            let mut backoff = ShieldTickBackoff::default();
            let secs: Vec<u64> = (0..7).map(|_| backoff.next_delay(&failing).as_secs()).collect();
            assert_eq!(secs, vec![10, 20, 40, 80, 160, 300, 300], "{reason}");
        }
        // Yielding changes nothing: it neither starts nor clears a back-off.
        let mut backoff = ShieldTickBackoff::default();
        let epoch: Result<(), String> = Err(SHIELD_EPOCH_NOT_ADOPTED.into());
        assert_eq!(backoff.next_delay(&epoch).as_secs(), 10);
        assert_eq!(backoff.next_delay(&Err(SHIELD_YIELDED.into())).as_secs(), 5);
        assert_eq!(backoff.next_delay(&epoch).as_secs(), 20);
        assert_eq!(
            classify_shield_failure(SHIELD_BUSY),
            ShieldFailure::Yielded
        );
    }

    #[tokio::test]
    async fn an_unadopted_epoch_requests_an_adoption_pass_and_nothing_else_does() {
        let _serial = GLOBAL_TRUST_STATE.lock().await;
        let pending = || async {
            tokio::time::timeout(std::time::Duration::from_millis(100), epoch_adoption_requested())
                .await
                .is_ok()
        };
        while pending().await {} // drain permits left by other tests
        // The deferral the PARTH tick reported triggers the apply pass at once.
        note_shield_deferral(SHIELD_EPOCH_NOT_ADOPTED);
        assert!(pending().await);
        assert!(!pending().await, "one request is one pass");
        // Unrelated deferrals never trigger one.
        for other in [SHIELD_BUSY, SHIELD_YIELDED, SHIELD_HANDOFF_MISMATCH, "service connect failed"] {
            note_shield_deferral(other);
        }
        assert!(!pending().await);
        // Established trust asks for adoption and ends the tick's back-off.
        let before = SHIELD_RETRY_EPOCH.load(std::sync::atomic::Ordering::SeqCst);
        record_trust_bridge_result(TRUST_BRIDGE_ATTEMPT.load(std::sync::atomic::Ordering::SeqCst), &Ok(()));
        assert!(pending().await);
        assert!(SHIELD_RETRY_EPOCH.load(std::sync::atomic::Ordering::SeqCst) > before);
        while pending().await {}
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn the_shield_tick_yields_to_the_epoch_apply_and_never_queues_for_the_lock() {
        let _serial = GLOBAL_TRUST_STATE.lock().await;
        // While the epoch apply waits for or holds the lock, the tick takes
        // nothing and makes no service call.
        {
            let _priority = EpochApplyPriority::claim();
            assert_eq!(acquire_tick_shield_lock().err().as_deref(), Some(SHIELD_YIELDED));
        }
        // Otherwise it takes the lock without waiting, and releases it when
        // the tick returns (the back-off sleep happens after that, lock-free).
        let tick = tokio::task::spawn_blocking(|| acquire_tick_shield_lock().map(drop))
            .await
            .unwrap();
        assert!(tick.is_ok());
        let held = tokio::task::spawn_blocking(|| crate::paths::acquire_machine_state_lock("fleet-shield-policy"))
            .await
            .unwrap();
        // (acquired and dropped on that thread; now a second holder blocks a tick)
        drop(held);
        let (release, hold) = std::sync::mpsc::channel::<()>();
        let (taken, wait_taken) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let _guard = crate::paths::acquire_machine_state_lock("fleet-shield-policy").unwrap();
            taken.send(()).unwrap();
            hold.recv().unwrap();
        });
        wait_taken.recv().unwrap();
        let started = std::time::Instant::now();
        let blocked = tokio::task::spawn_blocking(|| acquire_tick_shield_lock().err())
            .await
            .unwrap();
        assert_eq!(blocked.as_deref(), Some(SHIELD_BUSY));
        assert!(started.elapsed() < std::time::Duration::from_secs(1), "the tick must not queue");
        release.send(()).unwrap();
        holder.join().unwrap();
        assert_eq!(EPOCH_APPLY_PRIORITY.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    const G_OLD: &str = "df372735-0000-4000-8000-000000000001";
    const G_NEW: &str = "98455ed7-0000-4000-8000-000000000002";
    fn confirmed(generation: &str) -> GenerationEvidence {
        GenerationEvidence {
            trust_generation: Some(generation.into()),
            confirmed: true,
            service_policy_generation: Some(generation.into()),
            service_policy_version: Some(1),
        }
    }

    fn adopt(generation: &str, floor_reset: bool) -> EpochFloorDecision {
        EpochFloorDecision::Adopt(Some(crate::settings::EpochGeneration {
            generation: generation.into(),
            floor_reset,
            epoch_hash: None,
        }))
    }

    #[test]
    fn epoch_floor_is_per_generation_and_never_rolls_back_within_one() {
        // The PARTH case: floor 10 recorded under the old generation (or never
        // recorded), the new server epoch is 1 and the service confirmed it.
        assert_eq!(epoch_floor_decision(10, Some(G_OLD), 1, Some(G_NEW), Some(&confirmed(G_NEW))), adopt(G_NEW, true));
        assert_eq!(epoch_floor_decision(10, None, 1, Some(G_NEW), Some(&confirmed(G_NEW))), adopt(G_NEW, true));
        // Same generation: a lower epoch is a rollback, an equal one is just
        // the adopted epoch delivered again. Evidence changes nothing.
        assert_eq!(
            epoch_floor_decision(10, Some(G_NEW), 3, Some(G_NEW), Some(&confirmed(G_NEW))),
            EpochFloorDecision::NotNewer { rollback: true }
        );
        assert_eq!(
            epoch_floor_decision(10, Some(G_NEW), 10, Some(G_NEW), None),
            EpochFloorDecision::NotNewer { rollback: false }
        );
        // A legitimate same-generation increase still adopts (generation proven current).
        assert_eq!(epoch_floor_decision(1, Some(G_NEW), 2, Some(G_NEW), Some(&confirmed(G_NEW))), adopt(G_NEW, false));
        // A higher number in a new, current generation adopts and records it.
        assert_eq!(epoch_floor_decision(10, Some(G_OLD), 11, Some(G_NEW), Some(&confirmed(G_NEW))), adopt(G_NEW, false));
        // No generation bound to the epoch, nothing tracked: plain monotonic rule.
        assert_eq!(
            epoch_floor_decision(10, Some(G_OLD), 1, None, Some(&confirmed(G_NEW))),
            EpochFloorDecision::NotNewer { rollback: true }
        );
        assert_eq!(epoch_floor_decision(1, None, 2, None, None), EpochFloorDecision::Adopt(None));
        assert_eq!(epoch_floor_decision(1, None, 2, Some(G_NEW), None), EpochFloorDecision::Adopt(None));
    }

    #[test]
    fn a_replayed_old_generation_epoch_is_refused_whatever_its_number() {
        // Profile at the new generation (floor 1); a validly signed epoch of
        // the OLD generation numbered 10 is replayed. Adopting it would record
        // the old generation and open a rollback inside the new one.
        let service = confirmed(G_NEW);
        assert_eq!(
            epoch_floor_decision(1, Some(G_NEW), 10, Some(G_OLD), Some(&service)),
            EpochFloorDecision::Refused("epoch_trust_generation_differs")
        );
        // Also on a legacy profile that tracks nothing yet.
        assert_eq!(
            epoch_floor_decision(1, None, 10, Some(G_OLD), Some(&service)),
            EpochFloorDecision::Refused("epoch_trust_generation_differs")
        );
        // And when the service cannot be asked, a tracked profile fails closed.
        assert_eq!(
            epoch_floor_decision(1, Some(G_NEW), 10, Some(G_OLD), None),
            EpochFloorDecision::Refused("epoch_service_evidence_unavailable")
        );
    }

    #[test]
    fn an_envelope_less_higher_epoch_is_refused_once_a_generation_is_tracked() {
        assert_eq!(
            epoch_floor_decision(1, Some(G_NEW), 2, None, Some(&confirmed(G_NEW))),
            EpochFloorDecision::Refused("epoch_envelope_required")
        );
        // An untracked legacy profile keeps its behaviour (and records nothing).
        assert_eq!(epoch_floor_decision(1, None, 2, None, None), EpochFloorDecision::Adopt(None));
    }

    #[test]
    fn the_floor_reset_is_one_shot_per_generation() {
        let service = confirmed(G_NEW);
        // First lower epoch of the confirmed new generation resets...
        assert_eq!(epoch_floor_decision(10, Some(G_OLD), 1, Some(G_NEW), Some(&service)), adopt(G_NEW, true));
        // ...which records the generation, so the same confirmation can never
        // reset the floor again, however long the service keeps confirming it.
        assert_eq!(
            epoch_floor_decision(5, Some(G_NEW), 2, Some(G_NEW), Some(&service)),
            EpochFloorDecision::NotNewer { rollback: true }
        );
    }

    #[test]
    fn a_lower_epoch_from_an_unconfirmed_generation_is_refused_with_the_failing_condition() {
        let refused = |evidence: Option<GenerationEvidence>| {
            epoch_floor_decision(10, Some(G_OLD), 1, Some(G_NEW), evidence.as_ref())
        };
        // No service evidence (service down or older): fail closed.
        assert_eq!(refused(None), EpochFloorDecision::Refused("epoch_service_evidence_unavailable"));
        // The service trusts a different generation than the epoch.
        assert_eq!(
            refused(Some(confirmed(G_OLD))),
            EpochFloorDecision::Refused("epoch_trust_generation_differs")
        );
        // Trust matches but was never established by a provision/re-enrollment.
        let mut unconfirmed = confirmed(G_NEW);
        unconfirmed.confirmed = false;
        assert_eq!(refused(Some(unconfirmed)), EpochFloorDecision::Refused("epoch_trust_unconfirmed"));
        // Epoch 0 is never an enrollment epoch.
        assert_eq!(
            epoch_floor_decision(10, Some(G_OLD), 0, Some(G_NEW), Some(&confirmed(G_NEW))),
            EpochFloorDecision::Refused("epoch_version_invalid")
        );
        // Never below the policy the service already holds for that generation.
        let mut ahead = confirmed(G_NEW);
        ahead.service_policy_version = Some(4);
        assert_eq!(refused(Some(ahead)), EpochFloorDecision::Refused("epoch_below_service_floor"));
    }

    #[test]
    fn evidence_is_read_from_the_unprivileged_get_policy_reply() {
        // The real shape the service returns to the session-helper pinned path.
        let policy = serde_json::json!({
            "trust_bound": true,
            "trust_generation": G_NEW,
            "trust_generation_confirmed": true,
            "policy": {"enrollment_generation": G_NEW, "config": {"version": 1}, "shield_revision": 2},
        });
        let evidence = generation_evidence_from(&policy);
        assert_eq!(evidence, confirmed(G_NEW));
        assert!(matches!(
            epoch_floor_decision(10, None, 1, Some(G_NEW), Some(&evidence)),
            EpochFloorDecision::Adopt(Some(crate::settings::EpochGeneration { floor_reset: true, .. }))
        ));
        // A service that predates these fields cannot confirm anything.
        let old_service = serde_json::json!({"trust_bound": true, "policy": null});
        let evidence = generation_evidence_from(&old_service);
        assert_eq!(evidence.trust_generation, None);
        assert!(!evidence.confirmed);
        assert_eq!(
            epoch_floor_decision(10, Some(G_OLD), 1, Some(G_NEW), Some(&evidence)),
            EpochFloorDecision::Refused("epoch_service_evidence_unavailable")
        );
        // Unconfirmed trust is reported as such.
        let unconfirmed = serde_json::json!({"trust_generation": G_NEW, "trust_generation_confirmed": false});
        assert!(!generation_evidence_from(&unconfirmed).confirmed);
    }

    fn transaction(epoch_hash: &str) -> crate::settings::ShieldPolicyTransaction {
        serde_json::from_value(serde_json::json!({
            "epochVersion": 10, "epochSignatureHash": epoch_hash, "resolutionRevision": 3,
            "shieldRevision": 24, "attemptId": "attempt", "wasRunning": true,
            "wasFleetOwned": true, "expectedHash": "tuning", "localStopRequested": true,
            "prePauseMode": "balanced",
        }))
        .unwrap()
    }

    #[test]
    fn a_floor_reset_voids_only_other_epochs_shield_transactions() {
        let mut settings = crate::settings::create_default_settings();
        settings.app.fleet.privacy_shield_policy_transaction = Some(transaction("old-epoch"));
        // A reset for a different signed epoch leaves the old one out...
        assert!(shield_transaction_basis(&settings, true, "new-epoch")
            .app
            .fleet
            .privacy_shield_policy_transaction
            .is_none());
        // ...but the transaction for this very signed epoch keeps its
        // crash-recovery data (a paused Shield must still be restarted).
        let mut same = crate::settings::create_default_settings();
        same.app.fleet.privacy_shield_policy_transaction = Some(transaction("new-epoch"));
        let kept = shield_transaction_basis(&same, true, "new-epoch")
            .app
            .fleet
            .privacy_shield_policy_transaction
            .unwrap();
        assert!(kept.was_running && kept.local_stop_requested);
        assert_eq!(kept.pre_pause_mode.as_deref(), Some("balanced"));
        // Without a reset nothing is touched.
        assert!(shield_transaction_basis(&settings, false, "new-epoch")
            .app
            .fleet
            .privacy_shield_policy_transaction
            .is_some());
    }


}
