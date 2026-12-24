use base64::{engine::general_purpose, Engine as _};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(feature = "experimental-pq-licence")]
#[path = "../../runtime-support/license_hybrid_trust.rs"]
mod hybrid_trust;
#[cfg(all(windows, feature = "experimental-pq-licence"))]
#[path = "license_history.rs"]
mod hybrid_history;

#[cfg(windows)]
#[path = "licence_release_guard.rs"]
mod licence_release_guard;

// Key-file activation, paid-licence test and removal marker for the AD rollout (Lane 2).
#[path = "license_provision.rs"]
pub(crate) mod provision;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

const OFFLINE_GRACE_SECONDS: u64 = 7 * 24 * 60 * 60;
#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
const DEFAULT_TRIAL_ELIGIBILITY_CACHE_TTL_SECONDS: u64 = 12 * 60 * 60;
#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
const MIN_TRIAL_ELIGIBILITY_CACHE_TTL_SECONDS: u64 = 60 * 60;
#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
const MAX_TRIAL_ELIGIBILITY_CACHE_TTL_SECONDS: u64 = 24 * 60 * 60;
/// A routine entitlement check may happen every four hours, but it is always
/// read-only at the licensing worker.  D1 mutations are reserved for a real
/// lifecycle change such as a new activation or an explicit deactivation.
const LICENSE_SERVICE_REFRESH_INTERVAL_SECONDS: u64 = 4 * 60 * 60;
#[allow(dead_code)] // not reached in every feature combination or build path
const LICENSE_NETWORK_HINT: &str = "Check your connection or try another network; the licence service requires a quantum-resistant secure connection.";
// Allow ample room for a hybrid proof and legacy fields while bounding both
// declared-length and streaming/chunked server responses.
const LICENSE_RESPONSE_LIMIT: usize = 256 * 1024;

async fn read_license_response<T: serde::de::DeserializeOwned>(
    mut response: reqwest::Response,
) -> Result<T, String> {
    if response.content_length().is_some_and(|size| size > LICENSE_RESPONSE_LIMIT as u64) {
        return Err("License response is too large.".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "Could not read license response.")? {
        if bytes.len().checked_add(chunk.len()).is_none_or(|size| size > LICENSE_RESPONSE_LIMIT) {
            return Err("License response is too large.".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "License response is malformed.".into())
}
#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
#[cfg(test)]
const TRIAL_DURATION_SECONDS: u64 = 16 * 24 * 60 * 60; // 16 days
                                                       // Mainline ServaLabs verification material. The Ed25519 public key is public
                                                       // by design and is embedded in every release binary; only its matching private
                                                       // key remains in Cloudflare secrets. Build-time env vars still take precedence
                                                       // for OEM builds and planned key rotations.
const DEFAULT_LICENSE_API_BASE: &str = "https://wincommander-licensing.servalabs.com";
const DEFAULT_LICENSE_PUBLIC_KEY_B64: &str = "Z4ulYtrFLpOZYVLGpNo_PlegZsitTmJx2JwfyIqSJpY";

// White-label: the app identifier sent to the licence worker in
// activate/refresh/deactivate. Defaults to the ServaLabs identifier; an OEM
// build overrides it at compile time via the WINCMD_APP_ID env var (mirrors the
// WINCMD_LICENSE_* embedding in get_config). Build-time only — a release build
// bakes one fixed value; runtime/env cannot change it. The licence worker the
// build talks to must be configured with the same APP_ID.
const APP_ID: &str = match option_env!("WINCMD_APP_ID") {
    Some(v) => v,
    None => "com.servalabs.wincommander",
};
#[cfg(debug_assertions)]
static DOTENV_LOADED: OnceLock<()> = OnceLock::new();

// Cached once per process — spawning powershell.exe per call was wasteful.
static IS_PORTABLE: OnceLock<bool> = OnceLock::new();

// Device hash is stable for the process lifetime; cache it so repeated license
// checks don't re-spawn the WMI/CIM probes.
static DEVICE_HASH: OnceLock<String> = OnceLock::new();

#[derive(Debug)]
struct DeviceIdentity {
    portable: bool,
    motherboard_uuid: String,
    primary_disk_serial: String,
    system_drive_serial: Option<String>,
}

// Keep the probed identity together with the hash. A hardware probe can be
// temporarily unavailable during activation; keeping both values lets the
// verifier recognise the signed token made during that short-lived failure
// without trusting a caller-supplied identity.
static DEVICE_IDENTITY: OnceLock<DeviceIdentity> = OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SignedTokenEnvelope {
    payload: String,
    signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hybrid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedLicense {
    token: SignedTokenEnvelope,
    last_verified_at: u64,
    #[serde(default)]
    seats_used: Option<u32>,
    #[serde(default)]
    seat_limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LicenseClaims {
    #[serde(default)]
    license_id: Option<String>,
    device_hash: String,
    // Default: tokens minted before the `plan` claim existed carry no such
    // field; a missing-field deserialize error would fail-closed and lock out
    // existing paid customers. Absent `plan` == "" (not "trial"), which the
    // trial-aware status/entitlement logic treats as a normal licence.
    #[serde(default)]
    plan: String,
    /// Permanent local-software rights, independent of hosted-service terms.
    #[serde(default)]
    base_features: Vec<String>,
    /// Time-limited hosted or specialist rights (Investigator, Fleet, Netwall).
    #[serde(default)]
    service_features: Vec<String>,
    #[serde(default)]
    service_exp: Option<u64>,
    /// Last Unix second at which a paid Pro build may be delivered. `None`
    /// preserves lifetime and pre-claim entitlements.
    #[serde(default)]
    updates_entitled_until: Option<u64>,
    /// Legacy combined vector. New claims use the split vectors above.
    #[serde(default)]
    features: Vec<String>,
    iat: u64,
    exp: u64,
    pub license_exp: Option<u64>,
    iss: Option<String>,
    sub: Option<String>,
}

#[derive(Debug, Default, Serialize)]
struct LicenseStatus {
    configured: bool,
    licensed: bool,
    valid: bool,
    reason: Option<String>,
    plan: Option<String>,
    features: Vec<String>,
    /// Permanent local-software rights from the signed claim.
    base_features: Vec<String>,
    /// Term services that are active at the time this status is built.
    active_service_features: Vec<String>,
    /// Product entitlement end, if the product itself is time-limited.
    entitlement_expires_at: Option<u64>,
    /// Hosted/specialist service end, independent of retained Pro rights.
    service_expires_at: Option<u64>,
    updates_entitled_until: Option<u64>,
    update_entitled: bool,
    expires_at: Option<u64>,
    last_verified_at: Option<u64>,
    grace_until: Option<u64>,
    device_hash: String,
    seats_used: Option<u32>,
    seat_limit: Option<u32>,
    /// True when running as Windows To Go (portable OS from USB drive).
    is_portable: bool,
    /// Whether a free trial is currently active.
    trial_active: bool,
    /// Unix timestamp when the trial expires (if active).
    trial_expires_at: Option<u64>,
    /// True when no trial has ever been started on this device (trial is still claimable).
    trial_available: bool,
    /// A previously issued, unexpired trial can be recovered on this device.
    trial_recoverable: bool,
    /// True when a trial was started but has since expired. Features still work (soft expiry).
    trial_expired: bool,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)] // not reached in every feature combination or build path
struct WorkerTokenResponse {
    ok: bool,
    payload: Option<String>,
    signature: Option<String>,
    #[serde(default)]
    hybrid: Option<String>,
    error: Option<String>,
    #[serde(default)]
    entitlement_revoked: bool,
    #[serde(rename = "seatsUsed")]
    seats_used: Option<u32>,
    #[serde(rename = "seatLimit")]
    seat_limit: Option<u32>,
}

#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
#[derive(Debug, Deserialize)]
struct WorkerTrialStatusResponse {
    ok: bool,
    available: Option<bool>,
    #[serde(default)]
    recoverable: bool,
    #[serde(default, rename = "hybridRequired")]
    hybrid_required: bool,
    #[serde(rename = "cacheTtlSeconds", alias = "cache_ttl_seconds")]
    cache_ttl_seconds: Option<u64>,
}

#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
#[derive(Debug, Clone, Serialize, Deserialize)]
struct TrialEligibilityCache {
    version: u8,
    device_hash: String,
    checked_at: u64,
    ttl_seconds: u64,
    available: bool,
    #[serde(default)]
    recoverable: bool,
}

#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
#[derive(Debug, Clone, Copy)]
struct TrialAvailability {
    available: bool,
    recoverable: bool,
    #[cfg_attr(feature = "experimental-pq-licence", allow(dead_code))]
    hybrid_required: bool,
    cache_ttl_seconds: u64,
}

#[allow(dead_code)] // not reached in every feature combination or build path
fn worker_rejection(payload: &WorkerTokenResponse, fallback: &str) -> (bool, String) {
    if payload.entitlement_revoked {
        return (true, "License entitlement has been revoked.".to_string());
    }
    (
        false,
        payload
            .error
            .clone()
            .unwrap_or_else(|| fallback.to_string()),
    )
}

#[derive(Debug, Serialize)]
#[allow(dead_code)] // not reached in every feature combination or build path
struct WorkerActivateRequest<'a> {
    #[serde(rename = "licenseKey")]
    license_key: &'a str,
    #[serde(rename = "deviceHash")]
    device_hash: &'a str,
    #[serde(rename = "appId")]
    app_id: &'a str,
    #[serde(rename = "appVersion")]
    app_version: &'a str,
    #[serde(rename = "isPortable")]
    is_portable: bool,
}

#[cfg(not(feature = "experimental-pq-licence"))]
#[derive(Debug, Serialize)]
struct WorkerRefreshRequest<'a> {
    payload: &'a str,
    signature: &'a str,
    #[cfg(feature = "experimental-pq-licence")]
    #[serde(skip_serializing_if = "Option::is_none")]
    hybrid: Option<&'a str>,
    #[serde(rename = "deviceHash")]
    device_hash: &'a str,
    #[serde(rename = "appId")]
    app_id: &'a str,
    #[serde(rename = "appVersion")]
    app_version: &'a str,
    #[serde(rename = "isPortable")]
    is_portable: bool,
}

#[derive(Debug, Serialize)]
#[allow(dead_code)] // not reached in every feature combination or build path
struct WorkerDeactivateRequest<'a> {
    payload: &'a str,
    signature: &'a str,
    #[cfg(feature = "experimental-pq-licence")]
    #[serde(skip_serializing_if = "Option::is_none")]
    hybrid: Option<&'a str>,
    #[serde(rename = "deviceHash")]
    device_hash: &'a str,
    #[serde(rename = "appId")]
    app_id: &'a str,
}

/// The local SYSTEM service accepts this bounded, signed envelope from an
/// active interactive session. It assigns the machine-cache timestamp itself
/// and never accepts a path or an administrator decision from the renderer.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)] // not reached in every feature combination or build path
struct ServiceLicenseCacheWriteRequest<'a> {
    payload: &'a str,
    signature: &'a str,
    #[cfg(feature = "experimental-pq-licence")]
    hybrid: Option<&'a str>,
    seats_used: Option<u32>,
    seat_limit: Option<u32>,
}

#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
#[derive(Debug, Serialize)]
struct WorkerTrialRequest<'a> {
    #[serde(rename = "deviceHash")]
    device_hash: &'a str,
    #[serde(rename = "appId")]
    app_id: &'a str,
    #[serde(rename = "appVersion")]
    app_version: &'a str,
    #[serde(rename = "isPortable")]
    is_portable: bool,
    #[serde(rename = "hybridCapable")]
    hybrid_capable: bool,
    #[serde(rename = "trialProtocol")]
    trial_protocol: &'static str,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_else(|_| Duration::from_secs(0))
        .as_secs()
}

/// Write `data` to `path` atomically: write to a sibling temp file,
/// fsync it, then rename over the target. This prevents the license
/// cache and trial record from being torn / corrupted if the app
/// crashes or the host loses power mid-write — the prior plain
/// `fs::write` call could leave a half-written file that the next
/// load would refuse to parse, locking the user out of their
/// licence/trial state until they re-activated.
fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    // Licence refreshes from different Windows sessions must own separate staging files.
    crate::datastore_io::atomic_write(path, data)
}

// ── Windows To Go (WTG) detection ────────────────────────────────────
// Windows sets HKLM\...\Control\PortableOperatingSystem = 1 on every WTG
// boot. This is the authoritative flag; Get-Disk BusType=USB can misfire on
// USB-docked SSDs. Result is cached for the process lifetime via IS_PORTABLE.
#[cfg(windows)]
fn is_portable_os() -> bool {
    *IS_PORTABLE.get_or_init(|| {
        let mut cmd = Command::new("powershell");
        cmd.creation_flags(CREATE_NO_WINDOW);
        let output = cmd
            .args([
                "-NoProfile",
                "-Command",
                "(Get-ItemProperty -Path \
                 'HKLM:\\SYSTEM\\CurrentControlSet\\Control' \
                 -Name PortableOperatingSystem \
                 -ErrorAction SilentlyContinue).PortableOperatingSystem -eq 1",
            ])
            .output();
        matches!(output, Ok(out) if
            String::from_utf8_lossy(&out.stdout).trim() == "True")
    })
}

#[cfg(not(windows))]
fn is_portable_os() -> bool {
    false
}

/// Return the volume serial number of the system drive (e.g. `C:`) as an
/// 8-char uppercase hex string. Used as the stable HWID for WTG installs.
#[cfg(windows)]
fn get_system_drive_serial() -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
    let drive = std::env::var("SYSTEMDRIVE").unwrap_or_else(|_| "C:".to_string());
    let root: Vec<u16> = format!("{}\\\0", drive).encode_utf16().collect();
    let mut serial: u32 = 0;
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            &mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 {
        Some(format!("{:08X}", serial))
    } else {
        None
    }
}

#[cfg(not(windows))]
fn get_system_drive_serial() -> Option<String> {
    None
}

/// Backend gate — refuses if the caller doesn't have a paid entitlement.
/// Used by run_backend_script before dispatching any command tagged
/// `tier: "paid"` in the command tier map. Returns Err with a UI-safe
/// message that the frontend can surface (the LockedToggle / Paywall
/// already prevents this from happening through the normal UI; this
/// is the defence-in-depth backstop).
pub fn require_paid(feature: &str) -> Result<(), String> {
    if has_paid_entitlement() {
        Ok(())
    } else {
        Err(format!(
            "WinCommander Pro entitlement required for: {}. Activate a license or start the 16-day free trial.",
            feature
        ))
    }
}

fn claims_allow_paid_update(claims: &LicenseClaims, now: u64) -> bool {
    if claims.plan == "trial" {
        return claims.exp > now;
    }
    claims
        .updates_entitled_until
        .is_none_or(|updates_entitled_until| updates_entitled_until > now)
}

/// Backend authority for downloading or installing a paid build. Keeping
/// normal Pro unlocked after a membership lapses does not grant future builds.
pub fn has_update_entitlement() -> bool {
    let Ok((_, public_key_b64)) = get_config() else {
        return false;
    };
    let Ok(Some(cached)) = load_cached_license() else {
        return false;
    };
    let Ok(claims) = verify_token_claims(&cached.token, &public_key_b64) else {
        return false;
    };
    if !cache_history_verified(&cached) {
        return false;
    }
    device_hash_matches(&claims.device_hash)
        && features_from_verified_claims(&claims, cached.last_verified_at, now_unix())
            .iter()
            .any(|feature| feature == "paid")
        && claims_allow_paid_update(&claims, now_unix())
}

pub fn require_update_entitlement() -> Result<(), String> {
    if has_update_entitlement() {
        Ok(())
    } else {
        Err("Your Pro update entitlement has ended. The installed eligible Pro version remains usable; renew to install a later paid build.".to_string())
    }
}

/// Reads and verifies the current entitlement vector for this device.
/// Returns the features the device is entitled to (e.g. ["paid"] or
/// ["paid", "advanced"]) or an empty vec if no valid licence/trial.
///
/// Returns ["paid"] for an active 16-day trial — the trial is a worker-signed
/// token (plan "trial", features ["paid"]) cached exactly like a paid
/// licence, so it unlocks every paid feature via the SAME verification path
/// a paid licence uses. Returns the JWT's `features` claim for a valid paid
/// licence. Returns [] when the cached licence/trial token can't be
/// verified, the device hash no longer matches, or the token has expired
/// beyond the offline grace window — this includes a lapsed trial, which no
/// longer grants anything once its token expires.
pub fn current_features() -> Vec<String> {
    current_features_raw()
}

/// The cached licence token is the SOLE source of entitlement truth here —
/// for BOTH a paid licence and a server-issued 16-day trial (see
/// `start_trial()`, which stores the worker-signed trial token in the SAME
/// `license_cache.json` a real licence uses). The Pro sidecar
/// (`entitlement.rs`) reads that identical file, so Free and Pro can never
/// disagree about whether a trial is still active — unlike the old design,
/// where the trial was purely local and Pro had no way to see it at all.
///
/// Older releases short-circuited on a local trial file's mere existence,
/// so a lapsed trial could keep paid features unlocked. That local file has
/// been removed; the signed token's `exp` claim is the only trial gate.
fn current_features_raw() -> Vec<String> {
    let Ok((_, public_key_b64)) = get_config() else {
        return Vec::new();
    };
    let Ok(Some(cached)) = load_cached_license() else {
        return Vec::new();
    };
    let Ok(claims) = verify_token_claims(&cached.token, &public_key_b64) else {
        return Vec::new();
    };
    if !cache_history_verified(&cached) {
        return Vec::new();
    }

    if !device_hash_matches(&claims.device_hash) {
        return Vec::new();
    }

    features_from_verified_claims(&claims, cached.last_verified_at, now_unix())
}

/// Pure decision step, split out of `current_features_raw()` so the expiry
/// logic — the exact thing that regressed when this function used to check
/// `trial.json`'s mere existence instead of the token's `exp` — is
/// unit-testable without a real cached-license file or a live device-hash
/// probe. `claims` must already be signature- and device-hash-verified by
/// the caller; this only decides what a claim set that expired at `exp`,
/// last verified against the server at `last_verified_at`, grants at `now`.
fn features_from_verified_claims(
    claims: &LicenseClaims,
    last_verified_at: u64,
    now: u64,
) -> Vec<String> {
    // A trial is never granted a permanent base entitlement. Its signed token
    // remains the complete authority and expires exactly at `exp`.
    if claims.plan == "trial" {
        let trial_features = if claims.service_features.is_empty() {
            &claims.features
        } else {
            &claims.service_features
        };
        return if claims.exp > now {
            trial_features.clone()
        } else {
            Default::default()
        };
    }

    let has_split_features = !claims.base_features.is_empty()
        || !claims.service_features.is_empty()
        || claims.service_exp.is_some();
    if has_split_features {
        let mut features = claims.base_features.clone();
        if claims
            .service_exp
            .is_some_and(|service_exp| service_exp > now)
        {
            features.extend(claims.service_features.iter().cloned());
        }
        return features;
    }

    let in_grace = now <= last_verified_at.saturating_add(OFFLINE_GRACE_SECONDS);
    if claims.exp <= now && !in_grace {
        return Vec::new();
    }

    claims.features.clone()
}

/// True if the device has a valid paid entitlement OR an active 16-day trial.
/// "Paid entitlement" = the licence JWT's `features` vector contains
/// "paid". Used by gates
/// that don't care about specific feature names — just "is this user paid?"
pub fn has_paid_entitlement() -> bool {
    let features = current_features();
    features.iter().any(|f| f == "paid")
}

fn feature_vector_has_service(features: &[String], name: &str) -> bool {
    features.iter().any(|feature| feature == name)
}

/// True only when a currently active signed service claim contains `name`.
/// Permanent normal-Pro fallback (`paid`) never implies hosted/specialist
/// services such as Fleet, Investigator, or Netwall.
pub fn has_service_feature(name: &str) -> bool {
    feature_vector_has_service(&current_features(), name)
}

/// Central backend gate for term-based service capabilities.
pub fn require_service_feature(name: &str) -> Result<(), String> {
    if has_service_feature(name) {
        Ok(())
    } else {
        Err(format!(
            "An active {} service subscription is required.",
            name
        ))
    }
}

// ── Emergency self-destruct licence grace (owner policy 2026-07-01) ───
//
// The emergency wipe (destroy PIN / distress phrase / dead-man switch)
// must protect the user even if their Pro licence lapsed — refusing a
// duress wipe can get someone hurt. But an expired licence is not an
// unlimited free pass either. Policy: grant the full deep wipe ONCE on an
// expired licence, then refuse the Pro-only steps until renewal. A renewal
// (valid entitlement seen here) clears the marker so the one-time grace is
// available again for the NEXT lapse — "once per lapse", not "once ever".

fn emergency_grace_marker_path() -> Option<std::path::PathBuf> {
    crate::paths::machine_data_dir()
        .ok()
        .map(|d| d.join(".emergency_grace_used"))
}

/// True once the one-time expired-licence emergency grace has been consumed.
pub fn emergency_grace_used() -> bool {
    emergency_grace_marker_path()
        .map(|p| p.exists())
        .unwrap_or(false)
}

fn mark_emergency_grace_used() {
    if let Some(p) = emergency_grace_marker_path() {
        let _ = std::fs::write(&p, b"1");
    }
}

fn clear_emergency_grace() {
    if let Some(p) = emergency_grace_marker_path() {
        let _ = std::fs::remove_file(&p);
    }
}

/// Licence posture for the emergency destruct cascade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmergencyLicense {
    /// Valid paid entitlement (or trial soft-pass) — run everything.
    Licensed,
    /// Expired paid licence, first emergency since expiry — one-time grace granted.
    GraceGranted,
    /// Expired paid licence, grace already consumed — refuse the Pro-only steps.
    GraceExhausted,
    /// Pro sidecar not installed — the deep steps cannot run at all.
    ProMissing,
}

/// Decide (and, on the grace path, CONSUME) the emergency-wipe licence grace.
/// Call ONCE at the start of a cascade. A valid entitlement clears the marker
/// so the grace resets per lapse.
pub fn emergency_license_gate() -> EmergencyLicense {
    if !crate::pro_install::pro_is_installed() {
        return EmergencyLicense::ProMissing;
    }
    if has_paid_entitlement() {
        clear_emergency_grace();
        return EmergencyLicense::Licensed;
    }
    if emergency_grace_used() {
        EmergencyLicense::GraceExhausted
    } else {
        mark_emergency_grace_used();
        EmergencyLicense::GraceGranted
    }
}

/// True if the device is entitled to a specific named feature. The ordinary
/// "paid" entitlement grants paid features, except the investigator-only
/// "advanced" feature, which must be explicit in the signed feature vector.
#[allow(dead_code)]
pub fn has_entitlement(name: &str) -> bool {
    has_entitlement_in_features(&current_features(), name)
}

/// Feature matching for a verified entitlement vector. Keep specialist
/// services explicit: ordinary Pro's broad `paid` claim must not become a
/// download or launch credential for Investigator.
fn has_entitlement_in_features(features: &[String], name: &str) -> bool {
    let is_term_service = matches!(name, "advanced" | "fleet" | "netwall");
    features
        .iter()
        .any(|f| f == name || (!is_term_service && f == "paid"))
}

/// True when advanced mode is BOTH licence-eligible AND
/// the operator has explicitly opted in via the Settings diagnostics toggle.
///
/// When true, the rest of the binary must behave as an analysis tool:
///   - The dispatch layer (`run_backend_script`) refuses every Clear-* /
///     Erase-* / Remove-* PowerShell command (A1-c).
///   - The case-session gate (A2) must be open before any artifact read.
///   - The hash-chained audit log (A3) is active and stamps every
///     operation with the active licence's Ed25519 fingerprint.
///   - The Pro sidecar is not invoked at all (A1-e) — Pro features are
///     clear-shaped and would taint evidence.
///
/// The two conditions are:
///
/// 1. **Eligibility** — licence features array contains the literal
///    "advanced" claim (NOT granted by the ordinary "paid" feature;
///    the 16-day trial gives "paid" but never advanced).
///
/// 2. **Consent** — `settings.identity.advancedToolsEnabled == true`,
///    the same Settings diagnostics toggle that surfaces the Investigator panel
///    in the sidebar. Without explicit consent, the kill-switch stays
///    off so the operator's day-to-day commands (RAM disk dismount,
///    cache clears, etc.) keep working. Turning the toggle off
///    deactivates the advanced gate immediately — no app restart.
///
/// Earlier versions checked only condition 1, which meant any licence
/// carrying the "advanced" claim permanently armed the kill-switch
/// with no way for the user to step out of advanced mode without
/// switching licences. The toggle now gates both panel visibility AND
/// the dispatch refusal, making the UX coherent.
pub fn is_advanced_mode() -> bool {
    // Eligibility first — if the licence doesn't qualify, no toggle in
    // the world arms advanced mode. Cheap check; short-circuits early.
    let eligible = current_features().iter().any(|f| f == "advanced");
    if !eligible {
        return false;
    }

    // Consent — the user has flipped the Settings diagnostics toggle. Reading
    // settings is cached after first hit (see settings::read_settings),
    // so the per-dispatch cost is a HashMap lookup on the hot path.
    // On read failure we default to OFF: keeping the user functional
    // is preferred over silently arming a kill-switch they can't see.
    // The toggle is in `ideal.identity` — that's the user-desired state
    // section the Settings UI patches. `current` holds observed system
    // state, which doesn't apply here.
    match crate::settings::read_settings() {
        Ok(s) => s.ideal.identity.advanced_tools_enabled.unwrap_or(false),
        Err(_) => false,
    }
}

fn decode_b64_any(input: &str) -> Result<Vec<u8>, String> {
    general_purpose::URL_SAFE_NO_PAD
        .decode(input)
        .or_else(|_| general_purpose::URL_SAFE.decode(input))
        .or_else(|_| general_purpose::STANDARD.decode(input))
        .map_err(|e| format!("Failed to decode base64 value: {}", e))
}

fn pick_non_empty(values: &[&'static str]) -> &'static str {
    values
        .iter()
        .copied()
        .find(|v| !v.trim().is_empty())
        .unwrap_or("")
}

// F-2: dotenv loading + env-var override are confined to debug builds.
// In release builds, the licence API base and verification public key
// are sourced exclusively from the build-time `option_env!()` embed
// (see get_config). This prevents the "drop a .env next to the EXE to
// re-key licence verification" bypass.
#[cfg(debug_assertions)]
fn ensure_dotenv_loaded() {
    let _ = DOTENV_LOADED.get_or_init(|| {
        let _ = dotenvy::from_filename(".env");
        let _ = dotenvy::from_filename("../.env");
    });
}

#[cfg(debug_assertions)]
fn runtime_or_build(var_name: &str, build_fallback: &'static str) -> String {
    ensure_dotenv_loaded();
    std::env::var(var_name).unwrap_or_else(|_| build_fallback.to_string())
}

// Release builds: ignore the runtime environment entirely for licence
// config. The build-time embed is the single source of truth.
#[cfg(not(debug_assertions))]
fn runtime_or_build(_var_name: &str, build_fallback: &'static str) -> String {
    build_fallback.to_string()
}

fn get_config() -> Result<(String, String), String> {
    // Do not silently point an OEM app id at the ServaLabs tenant. OEM builds
    // remain fail-closed unless they provide their own endpoint and public key.
    let mainline_api_default = if APP_ID == "com.servalabs.wincommander" {
        DEFAULT_LICENSE_API_BASE
    } else {
        ""
    };
    let mainline_key_default = if APP_ID == "com.servalabs.wincommander" {
        DEFAULT_LICENSE_PUBLIC_KEY_B64
    } else {
        ""
    };
    let build_license_api_base = pick_non_empty(&[
        option_env!("WINCMD_LICENSE_API_BASE").unwrap_or(""),
        option_env!("LICENSE_API_BASE").unwrap_or(""),
        mainline_api_default,
    ]);
    let build_license_public_key_b64 = pick_non_empty(&[
        option_env!("WINCMD_LICENSE_PUBLIC_KEY").unwrap_or(""),
        option_env!("LICENSE_PUBLIC_KEY_B64").unwrap_or(""),
        mainline_key_default,
    ]);

    let runtime_license_api_base =
        runtime_or_build("WINCMD_LICENSE_API_BASE", build_license_api_base);
    let runtime_license_public_key_b64 =
        runtime_or_build("WINCMD_LICENSE_PUBLIC_KEY", build_license_public_key_b64);
    let license_api_base = runtime_license_api_base.trim().to_string();
    let license_public_key_b64 = runtime_license_public_key_b64.trim().to_string();

    if license_api_base.trim().is_empty() || license_public_key_b64.trim().is_empty() {
        return Err(
            "Licensing is not configured. Set WINCMD_LICENSE_API_BASE and WINCMD_LICENSE_PUBLIC_KEY (or LICENSE_PUBLIC_KEY_B64) at build time."
                .to_string(),
        );
    }
    Ok((
        license_api_base.trim_end_matches('/').to_string(),
        license_public_key_b64,
    ))
}

pub(crate) fn license_api_base() -> Result<String, String> {
    get_config().map(|(base, _)| base)
}

#[cfg(not(feature = "portable"))]
async fn trial_available_from_worker(
    api_base: &str,
    device_hash: &str,
) -> Option<TrialAvailability> {
    let client = crate::net::licence_http_client().ok()?;
    let response = client
        .post(format!("{}/trial/status", api_base))
        .json(&WorkerTrialRequest {
            device_hash,
            app_id: APP_ID,
            app_version: env!("CARGO_PKG_VERSION"),
            is_portable: false,
            hybrid_capable: cfg!(feature = "experimental-pq-licence"),
            trial_protocol: "recoverable-v3",
        })
        .send()
        .await
        .ok()?;
    let body = read_license_response::<WorkerTrialStatusResponse>(response).await.ok()?;
    trial_availability_from_response(body)
}

#[cfg(not(feature = "portable"))]
fn trial_availability_from_response(body: WorkerTrialStatusResponse) -> Option<TrialAvailability> {
    if body.available.unwrap_or(false) && body.recoverable { return None; }
    body.ok.then_some(TrialAvailability {
        available: body.available.unwrap_or(false) && (body.hybrid_required == cfg!(feature = "experimental-pq-licence")),
        recoverable: body.recoverable && body.hybrid_required == cfg!(feature = "experimental-pq-licence"),
        hybrid_required: body.hybrid_required,
        cache_ttl_seconds: bounded_trial_eligibility_cache_ttl(body.cache_ttl_seconds),
    })
}

#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
fn bounded_trial_eligibility_cache_ttl(worker_ttl_seconds: Option<u64>) -> u64 {
    match worker_ttl_seconds {
        Some(ttl)
            if (MIN_TRIAL_ELIGIBILITY_CACHE_TTL_SECONDS
                ..=MAX_TRIAL_ELIGIBILITY_CACHE_TTL_SECONDS)
                .contains(&ttl) =>
        {
            ttl
        }
        _ => DEFAULT_TRIAL_ELIGIBILITY_CACHE_TTL_SECONDS,
    }
}

#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
fn trial_eligibility_cache_path() -> Result<PathBuf, String> {
    // This is an advisory UI cache, never an entitlement decision. Keep it in
    // the current user's writable data directory so a standard-user launch can
    // suppress redundant status requests without weakening machine-wide token
    // protection or trial enforcement at the worker.
    Ok(crate::paths::user_data_dir()?.join("trial_eligibility_cache.json"))
}

#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
fn cached_trial_availability(
    cached: &TrialEligibilityCache,
    device_hash: &str,
    now: u64,
) -> Option<(bool, bool)> {
    let ttl = (MIN_TRIAL_ELIGIBILITY_CACHE_TTL_SECONDS..=MAX_TRIAL_ELIGIBILITY_CACHE_TTL_SECONDS)
        .contains(&cached.ttl_seconds)
        .then_some(cached.ttl_seconds)?;
    (cached.version == 2
        && !(cached.available && cached.recoverable)
        && cached.device_hash == device_hash
        && cached.checked_at <= now
        && now.saturating_sub(cached.checked_at) < ttl)
        .then_some((cached.available, cached.recoverable))
}

#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
fn cached_trial_availability_from_json(raw: &str, device_hash: &str, now: u64) -> Option<(bool, bool)> {
    let cached = serde_json::from_str::<TrialEligibilityCache>(raw).ok()?;
    cached_trial_availability(&cached, device_hash, now)
}

#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
fn load_trial_eligibility_cache(device_hash: &str, now: u64) -> Option<(bool, bool)> {
    // A negative or recovery result can change in another Windows account.
    let path = trial_eligibility_cache_path().ok()?;
    let raw = fs::read_to_string(path).ok()?;
    cached_trial_availability_from_json(&raw, device_hash, now).filter(|state| state.0 && !state.1)
}

#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
fn save_trial_eligibility_cache(device_hash: &str, availability: TrialAvailability) {
    let cached = TrialEligibilityCache {
        version: 2,
        device_hash: device_hash.to_string(),
        checked_at: now_unix(),
        ttl_seconds: bounded_trial_eligibility_cache_ttl(Some(availability.cache_ttl_seconds)),
        available: availability.available,
        recoverable: availability.recoverable,
    };
    let Ok(data) = serde_json::to_string(&cached) else {
        return;
    };
    let Some(path) = trial_eligibility_cache_path().ok() else {
        return;
    };
    let _ = atomic_write(&path, data.as_bytes());
}

#[cfg_attr(feature = "portable", allow(dead_code))] // portable edition has no trial
#[allow(dead_code)] // not reached in every feature combination or build path
fn clear_trial_eligibility_cache() {
    if let Ok(path) = trial_eligibility_cache_path() {
        let _ = fs::remove_file(path);
    }
}

fn license_service_refresh_is_due(last_verified_at: u64, now: u64) -> bool {
    last_verified_at > now
        || now.saturating_sub(last_verified_at) >= LICENSE_SERVICE_REFRESH_INTERVAL_SECONDS
}

fn paid_license_refresh_is_due(cached: &CachedLicense, claims: &LicenseClaims, now: u64) -> bool {
    claims.plan != "trial" && license_service_refresh_is_due(cached.last_verified_at, now)
}

fn license_file_path() -> Result<PathBuf, String> {
    // Per-MACHINE cache (%ProgramData%\WinCommander) so ONE activation covers
    // every Windows account on the device. Standard users read it directly,
    // while their verified activation is written through the fixed,
    // signature-checking SYSTEM service verb below. They never receive
    // ProgramData write access. Was per-user %APPDATA% — that gave each
    // account its own (un)licensed state.
    let mut path = crate::paths::machine_data_dir()?;
    path.push("license_cache.json");
    Ok(path)
}

fn load_cached_license() -> Result<Option<CachedLicense>, String> {
    let path = license_file_path()?;
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read cached license token: {}", e))?;
    let parsed: CachedLicense =
        serde_json::from_str(&raw).map_err(|e| format!("Invalid cached license format: {}", e))?;
    Ok(Some(parsed))
}

#[cfg(all(windows, feature = "experimental-pq-licence"))]
fn cache_history_request(cached: &CachedLicense) -> Option<serde_json::Value> {
    let hybrid = cached.token.hybrid.as_deref()?;
    Some(serde_json::json!({
        "payload": cached.token.payload,
        "signature": cached.token.signature,
        "hybrid": hybrid,
        "lastVerifiedAt": cached.last_verified_at,
    }))
}

#[cfg(all(windows, feature = "experimental-pq-licence"))]
fn cache_history_verified(cached: &CachedLicense) -> bool {
    cache_history_request(cached).is_some_and(hybrid_history::verify)
}

#[cfg(all(not(windows), feature = "experimental-pq-licence"))]
fn cache_history_verified(_cached: &CachedLicense) -> bool { false }

#[cfg(not(feature = "experimental-pq-licence"))]
fn cache_history_verified(_cached: &CachedLicense) -> bool { true }

#[cfg(feature = "experimental-pq-licence")]
async fn cache_history_verified_async(cached: &CachedLicense) -> bool {
    let cached = cached.clone();
    tokio::task::spawn_blocking(move || cache_history_verified(&cached))
        .await.unwrap_or(false)
}

#[cfg(not(feature = "experimental-pq-licence"))]
async fn cache_history_verified_async(_cached: &CachedLicense) -> bool { true }

fn deny_unconfirmed_history(status: &mut LicenseStatus) {
    status.valid = false;
    status.features.clear();
    status.base_features.clear();
    status.active_service_features.clear();
    status.update_entitled = false;
    status.trial_active = false;
    status.reason = Some("The local licence security check could not confirm this licence. Start the WinCommander service or reactivate your licence.".into());
}

#[allow(dead_code)] // not reached in every feature combination or build path
fn save_cached_license_direct(cached: &CachedLicense) -> Result<(), String> {
    #[cfg(windows)]
    let _release_guard = licence_release_guard::acquire()?;
    let path = license_file_path()?;
    let data = serde_json::to_string_pretty(cached)
        .map_err(|e| format!("Failed to encode cached license token: {}", e))?;
    atomic_write(&path, data.as_bytes())
}

#[cfg(windows)]
#[allow(dead_code)] // not reached in every feature combination or build path
fn direct_cache_write_permitted(elevated: bool) -> bool {
    elevated && !cfg!(feature = "experimental-pq-licence")
}

/// Persist a verified signed token without granting a standard user write
/// access to the shared ProgramData cache. Only classical builds may use an
/// elevated fallback; hybrid builds must retain the service's replay checks.
#[allow(dead_code)] // not reached in every feature combination or build path
async fn save_cached_license(cached: &CachedLicense) -> Result<(), String> {
    #[cfg(windows)]
    {
        let args = serde_json::to_value(ServiceLicenseCacheWriteRequest {
            payload: &cached.token.payload,
            signature: &cached.token.signature,
            #[cfg(feature = "experimental-pq-licence")]
            hybrid: cached.token.hybrid.as_deref(),
            seats_used: cached.seats_used,
            seat_limit: cached.seat_limit,
        })
        .map_err(|_| "License cache request could not be encoded.".to_string())?;
        match crate::svc_client::call(wincmd_shared::svc::STORE_LICENSE_CACHE_VERB, args).await {
            Ok(_) => Ok(()),
            Err(_error) if direct_cache_write_permitted(crate::startup_elevation::is_current_process_elevated()) => {
                save_cached_license_direct(cached)
            }
            Err(error) => Err(format!(
                "The local WinCommander service could not save this device license. Check the service and retry. {error}"
            )),
        }
    }
    #[cfg(not(windows))]
    {
        save_cached_license_direct(cached)
    }
}

const LICENSE_REMOVAL_ADMIN_REQUIRED: &str =
    "Administrator approval is required to remove this device license. Reopen WinCommander as an administrator and try again.";

/// License state is shared by every Windows account on this PC. Treat removal
/// like removing a building-wide access card: only an elevated administrator
/// may release the server seat and delete the protected machine cache.
fn license_removal_authorized(process_is_elevated: bool) -> Result<(), String> {
    process_is_elevated
        .then_some(())
        .ok_or_else(|| LICENSE_REMOVAL_ADMIN_REQUIRED.to_string())
}

fn require_license_removal_administrator() -> Result<(), String> {
    license_removal_authorized(crate::startup_elevation::is_current_process_elevated())
}

#[allow(dead_code)] // not reached in every feature combination or build path
fn clear_cached_license_inner() -> Result<(), String> {
    #[cfg(windows)]
    let _release_guard = licence_release_guard::acquire()?;
    let path = license_file_path()?;
    if path.exists() {
        fs::remove_file(path)
            .map_err(|e| format!("Failed to clear cached license token: {}", e))?;
    }
    Ok(())
}

#[cfg(windows)]
fn get_motherboard_uuid() -> String {
    // wmic.exe is removed by default on Windows 11 / ReviOS, so use the CIM
    // cmdlets (backed by the WMI service, which stays present) instead — an
    // empty serial here would collapse every machine to the same device hash.
    let mut cmd = Command::new("powershell");
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = cmd
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-CimInstance -ClassName Win32_ComputerSystemProduct).UUID",
        ])
        .output();
    if let Ok(out) = output {
        return String::from_utf8_lossy(&out.stdout).trim().to_string();
    }
    String::new()
}

#[cfg(windows)]
fn get_primary_disk_serial() -> String {
    // Disk index 0 = the system disk on the vast majority of machines.
    // Get-CimInstance replaces the removed wmic.exe (see get_motherboard_uuid).
    let mut cmd = Command::new("powershell");
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = cmd
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-CimInstance -ClassName Win32_DiskDrive | Where-Object { $_.Index -eq 0 }).SerialNumber",
        ])
        .output();
    if let Ok(out) = output {
        return String::from_utf8_lossy(&out.stdout).trim().to_string();
    }
    String::new()
}

fn read_device_identity() -> DeviceIdentity {
    let portable = is_portable_os();
    #[cfg(windows)]
    {
        if portable {
            DeviceIdentity {
                portable,
                motherboard_uuid: String::new(),
                primary_disk_serial: String::new(),
                system_drive_serial: get_system_drive_serial(),
            }
        } else {
            DeviceIdentity {
                portable,
                motherboard_uuid: get_motherboard_uuid(),
                primary_disk_serial: get_primary_disk_serial(),
                system_drive_serial: None,
            }
        }
    }

    #[cfg(not(windows))]
    {
        DeviceIdentity {
            portable,
            motherboard_uuid: String::new(),
            primary_disk_serial: String::new(),
            system_drive_serial: None,
        }
    }
}

fn device_identity() -> &'static DeviceIdentity {
    DEVICE_IDENTITY.get_or_init(read_device_identity)
}

fn hash_hardware_identity(motherboard_uuid: &str, primary_disk_serial: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update("wincommander-license-v1");
    hasher.update("|MB|");
    hasher.update(motherboard_uuid);
    hasher.update("|DS|");
    hasher.update(primary_disk_serial);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{:02x}", b)).collect()
}

fn hash_portable_identity(system_drive_serial: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update("wincommander-license-v1");
    hasher.update("|WTG|");
    hasher.update(system_drive_serial);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{:02x}", b)).collect()
}

fn hash_device_identity(identity: &DeviceIdentity) -> String {
    if identity.portable {
        let mut hasher = Sha256::new();
        hasher.update("wincommander-license-v1");
        hasher.update("|WTG|");
        if let Some(serial) = identity.system_drive_serial.as_deref() {
            hasher.update(serial);
        }
        let digest = hasher.finalize();
        digest.iter().map(|b| format!("{:02x}", b)).collect()
    } else {
        #[cfg(windows)]
        {
            hash_hardware_identity(&identity.motherboard_uuid, &identity.primary_disk_serial)
        }
        #[cfg(not(windows))]
        {
            let mut hasher = Sha256::new();
            hasher.update("wincommander-license-v1");
            for key in [
                "COMPUTERNAME",
                "USERDOMAIN",
                "PROCESSOR_IDENTIFIER",
                "NUMBER_OF_PROCESSORS",
                "OS",
            ] {
                hasher.update("|");
                hasher.update(std::env::var(key).unwrap_or_default());
            }
            let digest = hasher.finalize();
            digest.iter().map(|b| format!("{:02x}", b)).collect()
        }
    }
}

fn device_hash_matches_parts(
    claimed_hash: &str,
    portable: bool,
    motherboard_uuid: &str,
    primary_disk_serial: &str,
    system_drive_serial: Option<&str>,
) -> bool {
    if portable {
        return system_drive_serial
            .filter(|serial| !serial.trim().is_empty())
            .is_some_and(|serial| hash_portable_identity(serial) == claimed_hash);
    }

    let motherboard_uuid = motherboard_uuid.trim();
    let primary_disk_serial = primary_disk_serial.trim();
    if motherboard_uuid.is_empty() && primary_disk_serial.is_empty() {
        return false;
    }

    // The exact current identity is preferred. The two additional candidates
    // are compatibility for tokens signed while one CIM probe was unavailable;
    // at least one live machine identifier must still match.
    hash_hardware_identity(motherboard_uuid, primary_disk_serial) == claimed_hash
        || (!motherboard_uuid.is_empty()
            && !primary_disk_serial.is_empty()
            && (hash_hardware_identity(motherboard_uuid, "") == claimed_hash
                || hash_hardware_identity("", primary_disk_serial) == claimed_hash))
}

/// Verify the token's device binding against the live machine identity.
///
/// A token is signed by the licence worker before this function is reached.
/// If one CIM probe briefly returned no value during activation, accept the
/// corresponding signed degraded hash once the other identifier is confirmed;
/// never accept a hash when both live identifiers are unavailable.
fn device_hash_matches(claimed_hash: &str) -> bool {
    let identity = device_identity();
    device_hash_matches_parts(
        claimed_hash,
        identity.portable,
        &identity.motherboard_uuid,
        &identity.primary_disk_serial,
        identity.system_drive_serial.as_deref(),
    )
}

pub fn current_device_hash() -> String {
    // Memoized — identity is stable for the process lifetime and the Windows
    // probes spawn powershell, too costly to repeat on every license check.
    // Exposed crate-wide so startup_auth can salt the PIN KDF with it.
    DEVICE_HASH
        .get_or_init(|| hash_device_identity(device_identity()))
        .clone()
}

fn parse_and_verify_claims(
    payload: &str,
    signature_b64: &str,
    public_key_b64: &str,
) -> Result<LicenseClaims, String> {
    let key_bytes = decode_b64_any(public_key_b64)?;
    let signature_bytes = decode_b64_any(signature_b64)?;

    let key_arr: [u8; 32] = key_bytes
        .as_slice()
        .try_into()
        .map_err(|_| {
            "Public key must decode to exactly 32 bytes Ed25519 key material. Minisign-formatted Tauri updater keys are not directly supported for licensing signatures."
                .to_string()
        })?;
    let sig_arr: [u8; 64] = signature_bytes
        .as_slice()
        .try_into()
        .map_err(|_| "Signature must be exactly 64 bytes".to_string())?;

    let verifying_key =
        VerifyingKey::from_bytes(&key_arr).map_err(|e| format!("Invalid public key: {}", e))?;
    let signature = Signature::from_bytes(&sig_arr);

    verifying_key
        .verify_strict(payload.as_bytes(), &signature)
        .map_err(|e| format!("License signature validation failed: {}", e))?;

    serde_json::from_str(payload).map_err(|e| format!("Invalid signed payload: {}", e))
}

/// Experimental validation only. Not used by activation, cache, or service IPC.
/// Persistent rollback protection and coordinated deployment are still required.
#[cfg(feature = "experimental-pq-licence")]
#[allow(dead_code)]
fn parse_and_verify_hybrid_claims(
    envelope: &[u8],
    trust: &wincmd_pq_experiment::jws::Trust<'_>,
) -> Result<(LicenseClaims, u64), &'static str> {
    if envelope.is_empty()
        || envelope.len() > 32 * 1024
        || trust.purpose != wincmd_pq_experiment::Purpose::Licence
    {
        return Err("Invalid licence envelope");
    }
    let verified = wincmd_pq_experiment::jws::verify(envelope, trust)
        .map_err(|_| "Invalid licence signature")?;
    if verified.payload.is_empty() || verified.payload.len() > 16 * 1024 {
        return Err("Invalid licence payload");
    }
    let claims =
        serde_json::from_slice(&verified.payload).map_err(|_| "Invalid licence payload")?;
    Ok((claims, verified.epoch))
}

fn verify_token_claims(token: &SignedTokenEnvelope, public_key: &str) -> Result<LicenseClaims, String> {
    #[cfg(not(feature = "experimental-pq-licence"))]
    if token.hybrid.is_some() {
        return Err("This licence requires an updated WinCommander version.".into());
    }
    let claims = parse_and_verify_claims(&token.payload, &token.signature, public_key)?;
    #[cfg(feature = "experimental-pq-licence")]
    {
        let trust = hybrid_trust::configured().map_err(str::to_owned)?;
        verify_matching_hybrid(token, &trust.policy())?;
    }
    Ok(claims)
}

// An administrator may use a legacy token only to remove its seat;
// it never grants features or authorizes refresh in a hybrid build.
#[allow(dead_code)] // not reached in every feature combination or build path
fn verify_token_for_removal(token: &SignedTokenEnvelope, public_key: &str) -> Result<LicenseClaims, String> {
    #[cfg(feature = "experimental-pq-licence")]
    if token.hybrid.is_none() {
        return parse_and_verify_claims(&token.payload, &token.signature, public_key);
    }
    verify_token_claims(token, public_key)
}

#[cfg(feature = "experimental-pq-licence")]
fn verify_matching_hybrid(token: &SignedTokenEnvelope, trust: &wincmd_pq_experiment::jws::Trust<'_>) -> Result<(), String> {
    let hybrid = token.hybrid.as_deref().ok_or("Hybrid licence proof is required")?;
    if hybrid.len() > 32 * 1024 || trust.purpose != wincmd_pq_experiment::Purpose::Licence {
        return Err("Invalid hybrid licence proof".into());
    }
    let verified = wincmd_pq_experiment::jws::verify(hybrid.as_bytes(), trust).map_err(|_| "Invalid hybrid licence proof")?;
    if verified.payload != token.payload.as_bytes() { return Err("Hybrid licence does not match the classical licence".into()); }
    Ok(())
}

fn status_from_cached(
    cached: &CachedLicense,
    claims: &LicenseClaims,
    reason: Option<String>,
) -> LicenseStatus {
    let now = now_unix();
    let device_bound = device_hash_matches(&claims.device_hash);
    let features = if device_bound {
        features_from_verified_claims(claims, cached.last_verified_at, now)
    } else {
        Vec::new()
    };
    let valid = !features.is_empty();
    let reason = if device_bound {
        reason
    } else {
        Some(
            "License token is bound to a different device identity. Reactivate this device."
                .to_string(),
        )
    };
    let grace_until = cached
        .last_verified_at
        .saturating_add(OFFLINE_GRACE_SECONDS);

    // Choose the true license expiration for display if available
    let display_exp = claims.license_exp.unwrap_or(claims.exp);

    // A server-issued trial token (see start_trial()) is cached in the SAME
    // license_cache.json a paid licence uses and flows through this exact
    // function — the only marker distinguishing it is the `plan` claim the
    // worker mints as "trial". Surface that as trial_active/trial_expires_at
    // so the UI keeps showing the trial banner/countdown after a restart,
    // instead of rendering it as an indistinguishable ordinary licence.
    let is_trial = claims.plan == "trial";
    let is_term_service = |feature: &str| matches!(feature, "advanced" | "fleet" | "netwall");
    let (base_features, active_service_features) = if is_trial {
        (Vec::new(), features.clone())
    } else {
        (
            features
                .iter()
                .filter(|feature| !is_term_service(feature))
                .cloned()
                .collect(),
            features
                .iter()
                .filter(|feature| is_term_service(feature))
                .cloned()
                .collect(),
        )
    };

    LicenseStatus {
        configured: true,
        licensed: true,
        valid: device_bound && valid,
        reason,
        plan: Some(claims.plan.clone()),
        features,
        base_features,
        active_service_features,
        entitlement_expires_at: claims.license_exp,
        service_expires_at: claims.service_exp,
        updates_entitled_until: claims.updates_entitled_until,
        update_entitled: device_bound && valid && claims_allow_paid_update(claims, now),
        expires_at: Some(display_exp),
        last_verified_at: Some(cached.last_verified_at),
        grace_until: Some(grace_until),
        device_hash: current_device_hash(),
        seats_used: cached.seats_used,
        seat_limit: cached.seat_limit,
        is_portable: is_portable_os(),
        trial_active: is_trial && valid,
        trial_expires_at: if is_trial { Some(display_exp) } else { None },
        trial_available: false,
        trial_recoverable: false,
        trial_expired: is_trial && !valid,
    }
}

// `ensure_license_gate()` was removed in Phase 4 of the tier-split rollout.
// The Free binary launches without a license; per-feature paywall is enforced
// at the call site via license::require_paid (paid commands) and
// license::has_entitlement (granular checks). See OPEN_CORE.md.
//

#[tauri::command]
pub async fn get_license_status() -> Result<serde_json::Value, String> {
    get_license_status_inner().await
}

async fn get_license_status_inner() -> Result<serde_json::Value, String> {
    crate::log_message("debug", "[License] Checking license status...");
    let device_hash = current_device_hash();
    let config = get_config();
    if config.is_err() {
        let status = LicenseStatus {
            configured: false,
            licensed: false,
            valid: false,
            reason: Some(
                "No active license. Activate a license to unlock paid features.".to_string(),
            ),
            plan: None,
            features: vec![],
            base_features: vec![],
            active_service_features: vec![],
            entitlement_expires_at: None,
            service_expires_at: None,
            updates_entitled_until: None,
            update_entitled: false,
            expires_at: None,
            last_verified_at: None,
            grace_until: None,
            device_hash,
            seats_used: None,
            seat_limit: None,
            is_portable: is_portable_os(),
            trial_active: false,
            trial_expires_at: None,
            trial_available: false,
            trial_recoverable: false,
            trial_expired: false,
        };
        return serde_json::to_value(status).map_err(|e| e.to_string());
    }

    let (api_base, public_key_b64) = config?;
    #[cfg(feature = "portable")]
    let _ = api_base;
    let cached = load_cached_license()?;
    let Some(cached) = cached else {
        #[cfg(feature = "portable")]
        let (trial_available, trial_recoverable) = (false, false);
        #[cfg(not(feature = "portable"))]
        let (trial_available, trial_recoverable) = match load_trial_eligibility_cache(&device_hash, now_unix()) {
            Some(state) => state,
            None => match trial_available_from_worker(&api_base, &device_hash).await {
                Some(availability) => {
                    save_trial_eligibility_cache(&device_hash, availability);
                    (availability.available, availability.recoverable)
                }
                None => (false, false),
            },
        };
        let status = LicenseStatus {
            configured: true,
            licensed: false,
            valid: false,
            reason: Some("No active license.".to_string()),
            plan: None,
            features: vec![],
            base_features: vec![],
            active_service_features: vec![],
            entitlement_expires_at: None,
            service_expires_at: None,
            updates_entitled_until: None,
            update_entitled: false,
            expires_at: None,
            last_verified_at: None,
            grace_until: None,
            device_hash,
            seats_used: None,
            seat_limit: None,
            is_portable: is_portable_os(),
            trial_active: false,
            trial_expires_at: None,
            trial_available,
            trial_recoverable,
            trial_expired: false,
        };
        return serde_json::to_value(status).map_err(|e| e.to_string());
    };

    let claims = match verify_token_claims(&cached.token, &public_key_b64) {
        Ok(c) => c,
        Err(e) => {
            // Token signature doesn't verify with the current build key.
            // Do NOT erase the cache here — the token may still be usable after a key fix.
            // Return a non-valid status so the UI shows the problem without destroying the token.
            let status = LicenseStatus {
                configured: true,
                licensed: true,
                valid: false,
                reason: Some(if cfg!(feature = "experimental-pq-licence") {
                    "This licence needs reactivation. Enter your licence key to restore access; your existing licence is kept until then.".to_string()
                } else {
                    format!("Token verification failed (key mismatch): {}. Use Refresh to recover or re-activate.", e)
                }),
                plan: None,
                features: vec![],
                base_features: vec![],
                active_service_features: vec![],
                entitlement_expires_at: None,
                service_expires_at: None,
                updates_entitled_until: None,
                update_entitled: false,
                expires_at: None,
                last_verified_at: None,
                grace_until: None,
                device_hash,
                seats_used: None,
                seat_limit: None,
                is_portable: is_portable_os(),
                trial_active: false,
                trial_expires_at: None,
                trial_available: false,
                trial_recoverable: false,
                trial_expired: false,
            };
            return serde_json::to_value(status).map_err(|e| e.to_string());
        }
    };
    let mut status = status_from_cached(&cached, &claims, None);
    status.device_hash = device_hash;
    if !cache_history_verified_async(&cached).await {
        deny_unconfirmed_history(&mut status);
        return serde_json::to_value(status).map_err(|e| e.to_string());
    }

    let now = now_unix();
    if !status.valid {
        if let Some(grace_until) = status.grace_until {
            if now > grace_until {
                status.reason =
                    Some("License token expired and offline grace window ended.".to_string());
            } else {
                status.reason =
                    Some("License expired; running within offline grace window.".to_string());
            }
        }
    }

    serde_json::to_value(status).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn activate_license(license_key: String) -> Result<serde_json::Value, String> {
    #[cfg(all(windows, feature = "experimental-pq-licence"))]
    {
        let key = zeroize::Zeroizing::new(license_key);
        let trimmed = key.trim();
        if trimmed.is_empty() || trimmed.len() > 256 { return Err("License key is required.".into()); }
        let response = crate::svc_client::call(wincmd_shared::svc::ACTIVATE_HYBRID_LICENSE_VERB,
            serde_json::json!({"licenseKey": trimmed})).await;
        if !matches!(response, Ok(value) if value == serde_json::json!({"activated": true})) {
            return Err("Secure activation could not be confirmed. Keep WinCommander installed and retry.".into());
        }
        provision::clear_licence_removed();
        get_license_status().await
    }
    #[cfg(not(all(windows, feature = "experimental-pq-licence")))]
    {
    let (api_base, public_key_b64) = get_config()?;
    let license_key = zeroize::Zeroizing::new(license_key);
    let trimmed = license_key.trim();
    if trimmed.is_empty() {
        return Err("License key is required.".to_string());
    }

    let device_hash = current_device_hash();
    // DoH-aware client routes name resolution through Cloudflare so an
    // ISP-level DNS block on the license host (same problem we hit for
    // the update host) doesn't kill activation.
    let client = crate::net::licence_http_client()?;

    let response = client
        .post(format!("{}/license/activate", api_base))
        .json(&WorkerActivateRequest {
            license_key: trimmed,
            device_hash: &device_hash,
            app_id: APP_ID,
            app_version: env!("CARGO_PKG_VERSION"),
            is_portable: is_portable_os(),
        })
        .send()
        .await
        .map_err(|e| {
            crate::log_message(
                "error",
                &format!("[License] Activation request failed: {}", e),
            );
            format!("License server request failed: {}. {}", e, LICENSE_NETWORK_HINT)
        })?;

    let payload: WorkerTokenResponse = read_license_response(response)
        .await
        .map_err(|e| format!("Invalid license server response: {}", e))?;

    if !payload.ok {
        let (clear_cache, message) =
            worker_rejection(&payload, "License server rejected activation.");
        if clear_cache {
            let _ = clear_cached_license_inner();
        }
        return Err(message);
    }

    let signed_payload = payload
        .payload
        .ok_or_else(|| "License server did not return payload.".to_string())?;
    let signature = payload
        .signature
        .ok_or_else(|| "License server did not return signature.".to_string())?;

    let claims = verify_token_claims(&SignedTokenEnvelope {
        payload: signed_payload.clone(), signature: signature.clone(), hybrid: payload.hybrid.clone(),
    }, &public_key_b64)?;
    if claims.device_hash != device_hash {
        return Err("Activation token device hash mismatch.".to_string());
    }

    let cached = CachedLicense {
        token: SignedTokenEnvelope {
            payload: signed_payload,
            signature,
            hybrid: payload.hybrid,
        },
        last_verified_at: now_unix(),
        seats_used: payload.seats_used,
        seat_limit: payload.seat_limit,
    };
    save_cached_license(&cached).await?;
    provision::clear_licence_removed();

    #[cfg(feature = "experimental-pq-licence")]
    {
        let registered = crate::svc_client::call(wincmd_shared::svc::ENROL_HYBRID_LICENSE_VERB,
            serde_json::json!({"licenseKey": trimmed})).await;
        if !matches!(registered, Ok(value) if value == serde_json::json!({"enrolled": true})) {
            // Activation is already saved. Retain it and the pending device
            // identity so entering the same key again can safely retry.
            return Err("License activated, but secure device registration could not be confirmed. Check the WinCommander service and retry activation with the same key.".into());
        }
    }

    let status = status_from_cached(&cached, &claims, Some("License activated.".to_string()));
    serde_json::to_value(status).map_err(|e| e.to_string())
    }
}

/// Background refresh path. A fresh, verified paid token is returned locally;
/// only an overdue four-hour verification reaches the worker.
/// Trial tokens are signed once and deliberately never sent to the paid
/// `/license/refresh` endpoint.
#[tauri::command]
pub async fn refresh_license_if_due() -> Result<serde_json::Value, String> {
    let (_, public_key_b64) = match get_config() {
        Ok(config) => config,
        Err(_) => return get_license_status_inner().await,
    };
    let Some(cached) = load_cached_license()? else {
        return get_license_status_inner().await;
    };
    let claims = verify_token_claims(&cached.token, &public_key_b64)?;
    if !cache_history_verified_async(&cached).await {
        return Err("The local licence security check could not confirm this licence. Start the WinCommander service or reactivate your licence.".into());
    }
    if !device_hash_matches(&claims.device_hash) {
        return Err(
            "License token does not match this device. Reactivate this device.".to_string(),
        );
    }

    let status = status_from_cached(&cached, &claims, None);
    if claims.plan == "trial" {
        return serde_json::to_value(status).map_err(|e| e.to_string());
    }

    let now = now_unix();
    if paid_license_refresh_is_due(&cached, &claims, now) || !status.valid {
        return refresh_license().await;
    }

    serde_json::to_value(status).map_err(|e| e.to_string())
}

#[cfg(feature = "experimental-pq-licence")]
fn confirm_hybrid_renewal_reply(reply: &serde_json::Value) -> Result<(), String> {
    if reply == &serde_json::json!({"renewed": true}) { Ok(()) }
    else { Err("License renewal could not be confirmed.".into()) }
}

#[tauri::command]
pub async fn refresh_license() -> Result<serde_json::Value, String> {
    let (api_base, public_key_b64) = get_config()?;
    let cached =
        load_cached_license()?.ok_or_else(|| "No license token to refresh.".to_string())?;
    let cached_claims = verify_token_claims(&cached.token, &public_key_b64)?;
    if !cache_history_verified_async(&cached).await {
        return Err("The local licence security check could not confirm this licence. Start the WinCommander service or reactivate your licence.".into());
    }
    if !device_hash_matches(&cached_claims.device_hash) {
        return Err(
            "License token does not match this device. Reactivate this device.".to_string(),
        );
    }
    // A trial is a fixed, worker-signed 16-day token. It does not consume a
    // paid licence seat and must never hit the paid refresh endpoint.
    if cached_claims.plan == "trial" {
        let status = status_from_cached(&cached, &cached_claims, None);
        return serde_json::to_value(status).map_err(|e| e.to_string());
    }

    #[cfg(feature = "experimental-pq-licence")]
    {
        let _ = api_base;
        let reply = crate::svc_client::call(wincmd_shared::svc::RENEW_HYBRID_LICENSE_VERB, serde_json::json!({})).await?;
        confirm_hybrid_renewal_reply(&reply)?;
        let updated = load_cached_license()?.ok_or("Renewed license is unavailable.")?;
        let claims = verify_token_claims(&updated.token, &public_key_b64)?;
        if claims.license_id != cached_claims.license_id || claims.device_hash != cached_claims.device_hash
            || !device_hash_matches(&claims.device_hash) || !cache_history_verified_async(&updated).await {
            return Err("Renewed license does not match this device.".into());
        }
        let status = status_from_cached(&updated, &claims, Some("License refreshed.".to_string()));
        serde_json::to_value(status).map_err(|e| e.to_string())
    }

    #[cfg(not(feature = "experimental-pq-licence"))]
    {
    // Preserve the signed device binding for legacy deployed clients.
    let device_hash = cached_claims.device_hash.clone();
    let client = crate::net::licence_http_client()?;

    let response = client
        .post(format!("{}/license/refresh", api_base))
        .json(&WorkerRefreshRequest {
            payload: &cached.token.payload,
            signature: &cached.token.signature,
            #[cfg(feature = "experimental-pq-licence")]
            hybrid: cached.token.hybrid.as_deref(),
            device_hash: &device_hash,
            app_id: APP_ID,
            app_version: env!("CARGO_PKG_VERSION"),
            is_portable: is_portable_os(),
        })
        .send()
        .await
        .map_err(|e| format!("License refresh request failed: {}. {}", e, LICENSE_NETWORK_HINT))?;

    let payload: WorkerTokenResponse = read_license_response(response)
        .await
        .map_err(|e| format!("Invalid refresh response: {}", e))?;

    if !payload.ok {
        let (clear_cache, message) = worker_rejection(&payload, "License refresh rejected.");
        if clear_cache {
            let _ = clear_cached_license_inner();
            return Err(message);
        }
        // Server rejected the refresh (e.g. key mismatch, signature issue, server error).
        // Do NOT clear the local cache — the locally-cached token may still be valid
        // for offline use within the grace window. Just surface the error.
        return Err(format!("Server refresh failed: {}", message));
    }

    let signed_payload = payload
        .payload
        .ok_or_else(|| "Refresh response missing payload.".to_string())?;
    let signature = payload
        .signature
        .ok_or_else(|| "Refresh response missing signature.".to_string())?;

    let claims = verify_token_claims(&SignedTokenEnvelope {
        payload: signed_payload.clone(), signature: signature.clone(), hybrid: payload.hybrid.clone(),
    }, &public_key_b64)?;
    if claims.device_hash != device_hash {
        return Err("Refreshed token does not match this device.".to_string());
    }

    let refreshed_at = now_unix();
    let updated = CachedLicense {
        token: SignedTokenEnvelope {
            payload: signed_payload,
            signature,
            hybrid: payload.hybrid,
        },
        last_verified_at: refreshed_at,
        seats_used: payload.seats_used,
        seat_limit: payload.seat_limit,
    };
    save_cached_license(&updated).await?;

    let status = status_from_cached(&updated, &claims, Some("License refreshed.".to_string()));
    serde_json::to_value(status).map_err(|e| e.to_string())
    }
}

/// A paid licence removed by an administrator here stays removed: `--provision` honours the marker.
#[tauri::command]
pub async fn clear_license_cache() -> Result<(), String> {
    let was_paid = provision::holds_paid_licence();
    let outcome = clear_license_cache_inner().await;
    if outcome.is_ok() && was_paid {
        provision::record_licence_removed();
    }
    outcome
}

async fn clear_license_cache_inner() -> Result<(), String> {
    #[cfg(all(windows, feature = "experimental-pq-licence"))]
    {
        require_license_removal_administrator()?;
        release_hybrid_from_service().await
    }
    #[cfg(not(all(windows, feature = "experimental-pq-licence")))]
    {
    let Some(cached) = load_cached_license()? else {
        return Ok(());
    };
    let (_, public_key_b64) = get_config()?;
    let claims = verify_token_for_removal(&cached.token, &public_key_b64)?;

    require_license_removal_administrator()?;

    // Trial tokens have no paid seat. For a paid token, a local-only clear
    // would leave the server allocation occupied, so use the same confirmed
    // deactivation path as the visible Remove button.
    if claims.plan == "trial" {
        clear_cached_license_inner()
    } else {
        deactivate_license_internal().await
    }
    }
}

/// Start the one-time 16-day free trial for this device.
/// Fails if a trial was already started or if a paid license is already active.
///
/// SECURITY NOTE (was audit F-5, Medium — superseded 2026-07-10).
/// Trial state used to live ENTIRELY in `trial.json`, purely local, no
/// server contact. That made the trial unverifiable by the Pro sidecar
/// (which never trusts anything Free writes locally, per the C5 hardening
/// in `entitlement.rs`) — Pro refused every paid command during an
/// otherwise-"active" trial, and separately, a deleted `trial.json` let a
/// user re-claim the trial indefinitely.
///
/// Both are fixed the same way: the trial is now a real Ed25519-signed
/// token minted by `POST {WINCMD_LICENSE_API_BASE}/trial`, identical in
/// shape to a paid licence token (`plan: "trial"`, `features: ["paid"]`,
/// `exp` = now + 16 days), cached in the SAME `license_cache.json` a real
/// licence uses. Pro verifies it with zero Pro-side special-casing. The
/// worker enforces ONCE-PER-DEVICE server-side (a `device_trials` D1 row
/// keyed by `device_hash`) — deleting the local cache no longer re-claims
/// a trial, only the worker's row does, and that can't be deleted by the
/// client.
///
/// PRIVACY NOTE: this makes trial-start no longer fully offline — it now
/// sends this device's `device_hash` to the licence worker, the same
/// beacon every paid activation already sends. Before this change,
/// starting a trial made zero network calls.
#[tauri::command]
pub async fn start_trial() -> Result<serde_json::Value, String> {
    // The legacy desktop-owned exchange cannot be reconciled with a paid
    // activation or protected service state after a lost response. Do not
    // consume a trial until the service-owned protocol is paired end to end.
    #[cfg(feature = "experimental-pq-licence")]
    return Err("The free trial is temporarily unavailable while licence security is upgraded.".into());

    // Portable edition ships no trial — only a purchased key unlocks Pro, so the
    // most-copyable build has nothing to farm.
    #[cfg(all(feature = "portable", not(feature = "experimental-pq-licence")))]
    return Err(
        "The free trial isn't available in this edition — activate a license key.".to_string(),
    );

    #[cfg(all(not(feature = "portable"), not(feature = "experimental-pq-licence")))]
    {
        // Local fast-path check: refuses immediately if this device already
        // has ANY cached token (paid licence, or a trial token from a prior
        // successful call here) — avoids a pointless round trip for the
        // common case. This is NOT the security boundary: it reads a file
        // Free itself wrote, so it can be bypassed by deleting the cache.
        // The worker's `device_trials` table (checked server-side on every
        // /trial call below) is what actually enforces once-per-device.
        if load_cached_license()?.is_some() {
            return Err(
                "A license is already active on this device, or the free trial has already \
                 been used."
                    .to_string(),
            );
        }

        let (api_base, public_key_b64) = get_config()?;
        let device_hash = current_device_hash();
        let client = crate::net::licence_http_client()?;

        #[cfg(not(feature = "experimental-pq-licence"))]
        {
            let state = trial_available_from_worker(&api_base, &device_hash).await
                .ok_or("The trial service is temporarily unavailable. Please try again.")?;
            if state.hybrid_required {
                return Err("This trial requires an updated WinCommander version.".into());
            }
        }

        // A prior advisory result must not outlive an actual trial request.
        // The worker remains the sole once-per-device authority.
        clear_trial_eligibility_cache();

        let response = client
            .post(format!("{}/trial/v3", api_base))
            .json(&WorkerTrialRequest {
                device_hash: &device_hash,
                app_id: APP_ID,
                app_version: env!("CARGO_PKG_VERSION"),
                is_portable: is_portable_os(),
                hybrid_capable: cfg!(feature = "experimental-pq-licence"),
                trial_protocol: "recoverable-v3",
            })
            .send()
            .await
            .map_err(|e| {
                crate::log_message("error", &format!("[License] Trial request failed: {}", e));
                format!("Trial server request failed: {}. {}", e, LICENSE_NETWORK_HINT)
            })?;

        let payload: WorkerTokenResponse = read_license_response(response)
            .await
            .map_err(|e| format!("Invalid trial server response: {}", e))?;

        if !payload.ok {
            return Err(payload
                .error
                .unwrap_or_else(|| "Trial server rejected the request.".to_string()));
        }

        let signed_payload = payload
            .payload
            .ok_or_else(|| "Trial server did not return a token payload.".to_string())?;
        let signature = payload
            .signature
            .ok_or_else(|| "Trial server did not return a signature.".to_string())?;

        let claims = verify_token_claims(&SignedTokenEnvelope {
            payload: signed_payload.clone(), signature: signature.clone(), hybrid: payload.hybrid.clone(),
        }, &public_key_b64)?;
        if claims.device_hash != device_hash {
            return Err("Trial token device hash mismatch.".to_string());
        }

        let cached = CachedLicense {
            token: SignedTokenEnvelope {
                payload: signed_payload,
                signature,
                hybrid: payload.hybrid,
            },
            last_verified_at: now_unix(),
            seats_used: None,
            seat_limit: None,
        };
        save_cached_license(&cached).await?;
        // If the machine cache is later lost, ask the server whether the
        // original trial can be recovered instead of hiding the action.
        clear_trial_eligibility_cache();

        let status = status_from_cached(&cached, &claims, Some("Free trial started.".to_string()));
        serde_json::to_value(status).map_err(|e| e.to_string())
    }
}

#[cfg(all(windows, feature = "experimental-pq-licence"))]
fn parse_hybrid_release_reply(reply: serde_json::Value) -> Result<(), String> {
    if reply == serde_json::json!({"released": true}) { Ok(()) }
    else { Err("Licence release could not be confirmed. Check the service and connection, then retry.".into()) }
}

#[cfg(all(windows, feature = "experimental-pq-licence"))]
async fn release_hybrid_from_service() -> Result<(), String> {
    let reply = crate::svc_client::call(wincmd_shared::svc::RELEASE_HYBRID_LICENSE_VERB, serde_json::json!({}))
        .await.map_err(|_| "Licence release could not be confirmed. Check the service and connection, then retry.".to_string())?;
    parse_hybrid_release_reply(reply)
}

/// Why a seat release did not complete. The exit code and `reason` token are
/// the machine-readable contract read by the NSIS uninstall hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(all(windows, feature = "experimental-pq-licence"), allow(dead_code))] // the hybrid release path returns Other only
pub enum ReleaseFailureKind {
    /// Transport failure; the server never gave an answer.
    Offline,
    /// HTTP 408/425/429/5xx: the server could not process the release.
    ServerUnavailable,
    /// Any other HTTP answer (signature, device or app mismatch, cutover required).
    ServerRejected,
    CacheUnreadable,
    NotAdministrator,
    Other,
}

impl ReleaseFailureKind {
    pub const fn exit_code(self) -> i32 {
        match self {
            Self::Offline => 2,
            Self::ServerUnavailable | Self::ServerRejected => 3,
            Self::CacheUnreadable => 4,
            Self::NotAdministrator => 5,
            Self::Other => 6,
        }
    }

    pub const fn reason(self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::ServerUnavailable => "server_unavailable",
            Self::ServerRejected => "server_rejected",
            Self::CacheUnreadable => "cache_unreadable",
            Self::NotAdministrator => "not_administrator",
            Self::Other => "other",
        }
    }
}

#[derive(Debug)]
pub struct ReleaseFailure {
    pub kind: ReleaseFailureKind,
    pub http: Option<u16>,
    pub message: String,
}

impl ReleaseFailure {
    fn new(kind: ReleaseFailureKind, message: impl Into<String>) -> Self {
        Self { kind, http: None, message: message.into() }
    }

    pub fn other(message: String) -> Self {
        Self::new(ReleaseFailureKind::Other, message)
    }

    #[cfg_attr(all(windows, feature = "experimental-pq-licence"), allow(dead_code))] // the hybrid release path returns Other only
    fn from_http(status: u16, message: String) -> Self {
        Self { kind: classify_release_http_status(status), http: Some(status), message }
    }

    /// A body that could not be parsed. Only a non-success status says anything
    /// about the server; a malformed 2xx body is an unexpected condition.
    #[cfg_attr(all(windows, feature = "experimental-pq-licence"), allow(dead_code))] // the hybrid release path returns Other only
    fn from_unreadable_body(status: u16, message: String) -> Self {
        if (200..300).contains(&status) {
            Self { kind: ReleaseFailureKind::Other, http: Some(status), message }
        } else {
            Self::from_http(status, message)
        }
    }
}

/// Transient server-side statuses leave the seat state uncertain; every other
/// answer is a definitive rejection that must not be bypassed by the installer.
#[cfg_attr(all(windows, feature = "experimental-pq-licence"), allow(dead_code))] // the hybrid release path returns Other only
pub fn classify_release_http_status(status: u16) -> ReleaseFailureKind {
    match status {
        408 | 425 | 429 | 500..=599 => ReleaseFailureKind::ServerUnavailable,
        _ => ReleaseFailureKind::ServerRejected,
    }
}

const RELEASE_RESULT_FILE: &str = "licence-release-result.txt";
const RELEASE_MESSAGE_LIMIT: usize = 200;

/// One-line result for the uninstaller: `code=<n>; reason=<token>; http=<n|none>; message=<text>`.
/// Messages are control-character free and bounded; they never carry token material.
pub fn release_report(outcome: &Result<bool, ReleaseFailure>) -> (i32, String) {
    match outcome {
        Ok(released) => (
            0,
            format!(
                "code=0; reason={}; http=none; message=",
                if *released { "released" } else { "nothing_to_release" }
            ),
        ),
        Err(failure) => {
            let message: String = failure
                .message
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>()
                .trim()
                .chars()
                .take(RELEASE_MESSAGE_LIMIT)
                .collect();
            let http = failure.http.map_or_else(|| "none".to_string(), |s| s.to_string());
            (
                failure.kind.exit_code(),
                format!(
                    "code={}; reason={}; http={}; message={}",
                    failure.kind.exit_code(),
                    failure.kind.reason(),
                    http,
                    message
                ),
            )
        }
    }
}

/// Best effort: the GUI-subsystem executable may have no usable stdout/stderr
/// pipe under the installer, so the result also lands next to the executable
/// (the Program Files install directory is administrator-writable only).
pub fn write_release_result_file(line: &str) {
    if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(std::path::Path::parent) {
        let _ = fs::write(dir.join(RELEASE_RESULT_FILE), line);
    }
}

/// Contacts the server to release the seat, then removes the local cache.
/// If release cannot be confirmed, retain the protected recovery state.
pub async fn deactivate_license_internal() -> Result<(), String> {
    release_seat_classified().await.map_err(|failure| failure.message)
}

async fn release_seat_classified() -> Result<(), ReleaseFailure> {
    require_license_removal_administrator()
        .map_err(|m| ReleaseFailure::new(ReleaseFailureKind::NotAdministrator, m))?;
    #[cfg(all(windows, feature = "experimental-pq-licence"))]
    {
        // Only the service can establish protected release history. A stale
        // local trial token must not hide an outstanding paid activation.
        release_hybrid_from_service().await.map_err(ReleaseFailure::other)
    }
    #[cfg(not(all(windows, feature = "experimental-pq-licence")))]
    {
    let (api_base, public_key_b64) = get_config().map_err(ReleaseFailure::other)?;
    let cached = load_cached_license()
        .map_err(ReleaseFailure::other)?
        .ok_or_else(|| ReleaseFailure::other("No license token to deactivate.".to_string()))?;
    let device_hash = verify_token_for_removal(&cached.token, &public_key_b64)
    .ok()
    .filter(|claims| device_hash_matches(&claims.device_hash))
    .map(|claims| claims.device_hash.clone())
    .unwrap_or_else(current_device_hash);

    let client = crate::net::licence_http_client().map_err(ReleaseFailure::other)?;

    let response = client
        .post(format!("{}/license/deactivate", api_base))
        .json(&WorkerDeactivateRequest {
            payload: &cached.token.payload,
            signature: &cached.token.signature,
            #[cfg(feature = "experimental-pq-licence")]
            hybrid: cached.token.hybrid.as_deref(),
            device_hash: &device_hash,
            app_id: APP_ID,
        })
        .send()
        .await
        .map_err(|e| {
            ReleaseFailure::new(
                ReleaseFailureKind::Offline,
                format!(
                    "Deactivation request failed; the licence was kept so you can retry: {}. {}",
                    e, LICENSE_NETWORK_HINT
                ),
            )
        })?;
    let status = response.status().as_u16();

    let payload: WorkerTokenResponse = read_license_response(response).await.map_err(|e| {
        ReleaseFailure::from_unreadable_body(
            status,
            format!(
                "Invalid deactivation response; the licence was kept so you can retry: {}",
                e
            ),
        )
    })?;

    if !payload.ok {
        return Err(ReleaseFailure::from_http(
            status,
            payload.error.unwrap_or_else(|| {
                "Deactivation rejected by server; the licence was kept so you can retry.".to_string()
            }),
        ));
    }

    clear_cached_license_inner().map_err(ReleaseFailure::other)?;
    Ok(())
    }
}

/// Used by the explicit uninstaller path. A device without a cached licence
/// has nothing to release; any other outcome is reported with its class.
pub async fn release_license_seat_if_present() -> Result<bool, ReleaseFailure> {
    #[cfg(all(windows, feature = "experimental-pq-licence"))]
    {
        // Releasing the seat alone is insufficient: another process could
        // reactivate after the service replies but before uninstall finishes.
        // Keep uninstall closed until the service and server both own a
        // durable retirement fence that survives that entire handoff.
        Err(ReleaseFailure::other(
            "Uninstall is temporarily unavailable while licence security is being upgraded.".into(),
        ))
    }
    #[cfg(not(all(windows, feature = "experimental-pq-licence")))]
    {
    match load_cached_license() {
        Err(message) => return Err(ReleaseFailure::new(ReleaseFailureKind::CacheUnreadable, message)),
        Ok(None) => return Ok(false),
        Ok(Some(_)) => {}
    }
    release_seat_classified().await?;
    Ok(true)
    }
}

#[tauri::command]
pub async fn deactivate_license() -> Result<(), String> {
    let was_paid = provision::holds_paid_licence();
    deactivate_license_internal().await?;
    if was_paid {
        provision::record_licence_removed();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    #[cfg(all(windows, feature = "experimental-pq-licence"))]
    #[test]
    fn hybrid_release_reply_requires_exact_service_result() {
        assert_eq!(parse_hybrid_release_reply(serde_json::json!({"released": true})), Ok(()));
        for reply in [serde_json::json!({}), serde_json::json!({"released": false}), serde_json::json!({"released": "true"}),
            serde_json::json!({"released": true, "extra": 1})] {
            assert!(parse_hybrid_release_reply(reply).is_err());
        }
    }

    #[test]
    fn release_http_status_classification_separates_uncertain_from_rejected() {
        for status in [408u16, 425, 429, 500, 502, 503, 504, 599] {
            assert_eq!(classify_release_http_status(status), ReleaseFailureKind::ServerUnavailable, "{status}");
        }
        for status in [200u16, 301, 400, 401, 403, 404, 409, 426] {
            assert_eq!(classify_release_http_status(status), ReleaseFailureKind::ServerRejected, "{status}");
        }
    }

    #[test]
    fn release_failure_kinds_map_to_the_documented_exit_codes_and_reasons() {
        let table = [
            (ReleaseFailureKind::Offline, 2, "offline"),
            (ReleaseFailureKind::ServerUnavailable, 3, "server_unavailable"),
            (ReleaseFailureKind::ServerRejected, 3, "server_rejected"),
            (ReleaseFailureKind::CacheUnreadable, 4, "cache_unreadable"),
            (ReleaseFailureKind::NotAdministrator, 5, "not_administrator"),
            (ReleaseFailureKind::Other, 6, "other"),
        ];
        for (kind, code, reason) in table {
            assert_eq!((kind.exit_code(), kind.reason()), (code, reason));
        }
    }

    #[test]
    fn unreadable_release_body_is_uncertain_only_for_a_failing_status() {
        assert_eq!(ReleaseFailure::from_unreadable_body(502, "x".into()).kind, ReleaseFailureKind::ServerUnavailable);
        assert_eq!(ReleaseFailure::from_unreadable_body(401, "x".into()).kind, ReleaseFailureKind::ServerRejected);
        assert_eq!(ReleaseFailure::from_unreadable_body(200, "x".into()).kind, ReleaseFailureKind::Other);
    }

    #[test]
    fn release_report_is_a_single_bounded_line_with_the_server_503_text() {
        let failure = ReleaseFailure::from_http(503, "License service is temporarily unavailable.".into());
        assert_eq!(
            release_report(&Err(failure)),
            (3, "code=3; reason=server_unavailable; http=503; message=License service is temporarily unavailable.".to_string())
        );
        let noisy = ReleaseFailure::new(ReleaseFailureKind::Offline, format!("a\r\nb\t{}", "x".repeat(500)));
        let (code, line) = release_report(&Err(noisy));
        assert_eq!(code, 2);
        assert!(line.starts_with("code=2; reason=offline; http=none; message=a  b "));
        assert!(!line.contains(['\r', '\n', '\t']));
        assert_eq!(line.len(), "code=2; reason=offline; http=none; message=".len() + RELEASE_MESSAGE_LIMIT);
        assert_eq!(release_report(&Ok(false)), (0, "code=0; reason=nothing_to_release; http=none; message=".to_string()));
        assert_eq!(release_report(&Ok(true)).0, 0);
    }

    #[tokio::test]
    async fn license_response_is_bounded_for_fixed_and_chunked_bodies() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        async fn response(body: Vec<u8>, chunked: bool) -> reqwest::Response {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 1024];
                let _ = socket.read(&mut request).await;
                let header = if chunked {
                    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_string()
                } else {
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())
                };
                if socket.write_all(header.as_bytes()).await.is_err() { return; }
                if chunked {
                    if socket.write_all(format!("{:x}\r\n", body.len()).as_bytes()).await.is_err() { return; }
                    let _ = socket.write_all(&body).await;
                    let _ = socket.write_all(b"\r\n0\r\n\r\n").await;
                } else {
                    let _ = socket.write_all(&body).await;
                }
            });
            reqwest::Client::builder().no_proxy().build().unwrap()
                .get(format!("http://{addr}/")).send().await.unwrap()
        }

        let prefix = b"{\"data\":\"";
        let suffix = b"\"}";
        let mut exact = prefix.to_vec();
        exact.resize(LICENSE_RESPONSE_LIMIT - suffix.len(), b'x');
        exact.extend_from_slice(suffix);
        for chunked in [false, true] {
            let parsed: serde_json::Value = read_license_response(response(exact.clone(), chunked).await).await.unwrap();
            assert_eq!(parsed["data"].as_str().unwrap().len(), LICENSE_RESPONSE_LIMIT - prefix.len() - suffix.len());
            let mut oversized = exact.clone();
            oversized.push(b' ');
            assert!(read_license_response::<serde_json::Value>(response(oversized, chunked).await).await.is_err());
        }
        assert!(read_license_response::<serde_json::Value>(response(b"{".to_vec(), false).await).await.is_err());
    }

    #[cfg(all(windows, feature = "experimental-pq-licence"))]
    #[test]
    fn hybrid_licence_history_request_binds_observed_verification_time() {
        let mut cached = CachedLicense {
            token: SignedTokenEnvelope { payload: "p".into(), signature: "s".into(), hybrid: Some("h".into()) },
            last_verified_at: 99,
            seats_used: None,
            seat_limit: None,
        };
        assert_eq!(cache_history_request(&cached).unwrap()["lastVerifiedAt"], 99);
        cached.token.hybrid = None;
        assert!(cache_history_request(&cached).is_none());
    }

    #[test]
    fn hybrid_licence_unconfirmed_history_never_grants_features_or_updates() {
        let mut status = LicenseStatus {
            licensed: true,
            valid: true,
            features: vec!["paid".into()],
            base_features: vec!["paid".into()],
            active_service_features: vec!["advanced".into()],
            update_entitled: true,
            trial_active: true,
            ..LicenseStatus::default()
        };
        deny_unconfirmed_history(&mut status);
        assert!(status.licensed);
        assert!(!status.valid && !status.update_entitled && !status.trial_active);
        assert!(status.features.is_empty() && status.base_features.is_empty() && status.active_service_features.is_empty());
        assert!(status.reason.is_some());
    }

    #[cfg(windows)]
    #[test]
    fn hybrid_licence_service_rejection_cannot_be_bypassed_by_elevation() {
        assert!(!direct_cache_write_permitted(false));
        assert_eq!(
            direct_cache_write_permitted(true),
            !cfg!(feature = "experimental-pq-licence")
        );
    }

    #[cfg(feature = "experimental-pq-licence")]
    #[test]
    fn hybrid_licence_worker_output_is_accepted_by_desktop() {
        use wincmd_pq_experiment::{jws, Purpose, ML_DSA_65_PUBLIC_KEY_LEN};
        let fixture: serde_json::Value = serde_json::from_str(include_str!("../../commander-svc/src/fixtures/workers-hybrid-licence.json")).unwrap();
        let ed: [u8; 32] = URL_SAFE_NO_PAD.decode(fixture["publicEd"].as_str().unwrap()).unwrap().try_into().unwrap();
        let pq: [u8; ML_DSA_65_PUBLIC_KEY_LEN] = URL_SAFE_NO_PAD.decode(fixture["publicPq"].as_str().unwrap()).unwrap().try_into().unwrap();
        let trust = jws::Trust { purpose: Purpose::Licence, minimum_epoch: 7, ed_key_id: "ed-key", ed25519_public: &ed, pq_key_id: "pq-key", ml_dsa_65_public: &pq };
        let mut token = SignedTokenEnvelope {
            payload: fixture["payload"].as_str().unwrap().to_owned(),
            signature: fixture["signature"].as_str().unwrap().to_owned(),
            hybrid: Some(fixture["hybrid"].as_str().unwrap().to_owned()),
        };
        let claims = parse_and_verify_claims(&token.payload, &token.signature, fixture["publicClassical"].as_str().unwrap()).unwrap();
        assert_eq!(claims.device_hash, "device-test");
        assert!(verify_matching_hybrid(&token, &trust).is_ok());
        token.hybrid = None;
        assert!(verify_matching_hybrid(&token, &trust).is_err());
    }

    #[cfg(feature = "experimental-pq-licence")]
    #[test]
    fn hybrid_licence_retired_proof_cannot_authorize_refresh() {
        let retired: serde_json::Value = serde_json::from_str(include_str!("../../commander-svc/src/fixtures/workers-hybrid-licence.json")).unwrap();
        let token = SignedTokenEnvelope {
            payload: retired["payload"].as_str().unwrap().to_owned(),
            signature: retired["signature"].as_str().unwrap().to_owned(),
            hybrid: Some(retired["hybrid"].as_str().unwrap().to_owned()),
        };
        let current: serde_json::Value = serde_json::from_str(include_str!("../../commander-svc/src/fixtures/hybrid-licence-test.json")).unwrap();
        if option_env!("WINCMD_PQ_LIC_ED_KEY") == current["publicEd"].as_str()
            && option_env!("WINCMD_PQ_LIC_MLDSA_KEY") == current["publicPq"].as_str() {
            assert!(verify_token_claims(&token, retired["publicClassical"].as_str().unwrap()).is_err());
        }
    }

    #[cfg(feature = "experimental-pq-licence")]
    #[test]
    fn hybrid_licence_cache_requires_matching_proof_and_allows_legacy_removal_only() {
        use ed25519_dalek::{Signer, SigningKey};
        use wincmd_pq_experiment::{jws, Purpose, ML_DSA_65_PUBLIC_KEY_LEN};
        let fixture: serde_json::Value = serde_json::from_str(include_str!("../../commander-svc/src/fixtures/hybrid-licence-test.json")).unwrap();
        let ed: [u8;32] = URL_SAFE_NO_PAD.decode(fixture["publicEd"].as_str().unwrap()).unwrap().try_into().unwrap();
        let pq: [u8;ML_DSA_65_PUBLIC_KEY_LEN] = URL_SAFE_NO_PAD.decode(fixture["publicPq"].as_str().unwrap()).unwrap().try_into().unwrap();
        let trust = jws::Trust { purpose: Purpose::Licence, minimum_epoch: 7, ed_key_id: "ed-key", ed25519_public: &ed, pq_key_id: "pq-key", ml_dsa_65_public: &pq };
        let signing_key = SigningKey::from_bytes(&[7;32]);
        let public = URL_SAFE_NO_PAD.encode(signing_key.verifying_key().to_bytes());
        let payload = String::from_utf8(URL_SAFE_NO_PAD.decode(fixture["jws"]["payload"].as_str().unwrap()).unwrap()).unwrap();
        let mut token = SignedTokenEnvelope { signature: URL_SAFE_NO_PAD.encode(signing_key.sign(payload.as_bytes()).to_bytes()), payload, hybrid: Some(serde_json::to_string(&fixture["jws"]).unwrap()) };
        assert!(verify_matching_hybrid(&token, &trust).is_ok());
        let roundtrip: SignedTokenEnvelope = serde_json::from_slice(&serde_json::to_vec(&token).unwrap()).unwrap();
        assert!(verify_matching_hybrid(&roundtrip, &trust).is_ok());
        let args = ServiceLicenseCacheWriteRequest { payload: &token.payload, signature: &token.signature, hybrid: token.hybrid.as_deref(), seats_used: None, seat_limit: None };
        assert_eq!(serde_json::to_value(args).unwrap()["hybrid"].as_str(), token.hybrid.as_deref());
        if option_env!("WINCMD_PQ_LIC_ED_KEY") == fixture["publicEd"].as_str()
            && option_env!("WINCMD_PQ_LIC_MLDSA_KEY") == fixture["publicPq"].as_str()
            && option_env!("WINCMD_PQ_LIC_ED_ID") == Some("ed-key")
            && option_env!("WINCMD_PQ_LIC_MLDSA_ID") == Some("pq-key")
            && option_env!("WINCMD_PQ_LIC_EPOCH").and_then(|v| v.parse::<u64>().ok()).is_some_and(|v| (1..=7).contains(&v))
        {
            assert!(verify_token_claims(&token, &public).is_ok());
        }
        let original = token.hybrid.take().unwrap();
        assert!(verify_token_claims(&token, &public).is_err());
        assert!(verify_token_for_removal(&token, &public).is_ok());
        token.hybrid = Some(original);
        token.payload.push(' ');
        token.signature = URL_SAFE_NO_PAD.encode(signing_key.sign(token.payload.as_bytes()).to_bytes());
        assert!(verify_matching_hybrid(&token, &trust).is_err());
        assert!(verify_token_for_removal(&token, &public).is_err());
    }

    #[cfg(feature = "experimental-pq-licence")]
    #[test]
    fn hybrid_licence_claims_require_both_signatures_and_local_policy() {
        use wincmd_pq_experiment::{jws, Purpose, ML_DSA_65_PUBLIC_KEY_LEN};
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../commander-svc/src/fixtures/hybrid-licence-test.json"
        ))
        .unwrap();
        let ed: [u8; 32] = URL_SAFE_NO_PAD
            .decode(fixture["publicEd"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        let pq: [u8; ML_DSA_65_PUBLIC_KEY_LEN] = URL_SAFE_NO_PAD
            .decode(fixture["publicPq"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        let trust = jws::Trust {
            purpose: Purpose::Licence,
            minimum_epoch: 7,
            ed_key_id: "ed-key",
            ed25519_public: &ed,
            pq_key_id: "pq-key",
            ml_dsa_65_public: &pq,
        };
        let token = serde_json::to_vec(&fixture["jws"]).unwrap();
        let (claims, epoch) = parse_and_verify_hybrid_claims(&token, &trust).unwrap();
        assert_eq!(claims.device_hash, "device-test");
        assert_eq!((claims.iat, claims.exp, epoch), (1000, 2000, 7));
        for index in 0..2 {
            let mut changed = fixture["jws"].clone();
            let mut sig = URL_SAFE_NO_PAD
                .decode(changed["signatures"][index]["signature"].as_str().unwrap())
                .unwrap();
            sig[0] ^= 1;
            changed["signatures"][index]["signature"] = URL_SAFE_NO_PAD.encode(sig).into();
            assert!(
                parse_and_verify_hybrid_claims(&serde_json::to_vec(&changed).unwrap(), &trust)
                    .is_err()
            );
        }
        let stale = jws::Trust {
            minimum_epoch: 8,
            ..trust
        };
        assert!(parse_and_verify_hybrid_claims(&token, &stale).is_err());
        assert!(parse_and_verify_hybrid_claims(&vec![b' '; 32 * 1024 + 1], &stale).is_err());
    }

    #[test]
    fn device_license_removal_requires_an_elevated_administrator_token() {
        assert!(license_removal_authorized(true).is_ok());
        assert_eq!(
            license_removal_authorized(false).unwrap_err(),
            LICENSE_REMOVAL_ADMIN_REQUIRED
        );
    }

    #[test]
    fn license_write_preserves_another_sessions_staging_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("license_cache.json");
        let other_staging = directory.path().join(".license_cache.json.tmp");
        fs::write(&other_staging, b"another session's pending token").unwrap();

        atomic_write(&path, b"this session's complete token").unwrap();

        assert_eq!(fs::read(path).unwrap(), b"this session's complete token");
        assert_eq!(
            fs::read(other_staging).unwrap(),
            b"another session's pending token"
        );
    }

    #[test]
    fn concurrent_license_writes_publish_complete_tokens() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("license_cache.json");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let writers: Vec<_> = (0..8)
            .map(|index| {
                let path = path.clone();
                let barrier = std::sync::Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let payload = vec![index as u8; 32_768 + index * 8_191];
                    barrier.wait();
                    atomic_write(&path, &payload).unwrap();
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let saved = fs::read(path).unwrap();
        assert!((0..8).any(|index| saved == vec![index as u8; 32_768 + index * 8_191]));
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn ordinary_pro_cannot_satisfy_investigator_entitlement() {
        let ordinary_pro = vec!["paid".to_string()];
        assert!(!has_entitlement_in_features(&ordinary_pro, "advanced"));
        assert!(has_entitlement_in_features(&ordinary_pro, "paid"));
        assert!(has_entitlement_in_features(
            &["paid".to_string(), "advanced".to_string()],
            "advanced"
        ));
    }
    use ed25519_dalek::SigningKey;

    /// Test fixture: a throwaway Ed25519 keypair generated fresh per test.
    /// This is NOT the production licence-worker key — it exists purely so
    /// we can exercise `parse_and_verify_claims`'s pure verification logic
    /// (signature check, key decode, device-hash binding) without any real
    /// private key material.
    fn test_keypair() -> (SigningKey, String) {
        let signing_key = SigningKey::generate(&mut rand::rng());
        let public_key_b64 = URL_SAFE_NO_PAD.encode(signing_key.verifying_key().to_bytes());
        (signing_key, public_key_b64)
    }


    #[test]
    fn fresh_trial_eligibility_cache_is_device_bound_and_uses_worker_ttl() {
        let now = 1_000_000;
        let cache = TrialEligibilityCache {
            version: 2,
            device_hash: "device-a".to_string(),
            checked_at: now - 1,
            ttl_seconds: 43_200,
            available: true,
            recoverable: false,
        };
        let raw = serde_json::to_string(&cache).expect("serialize trial cache");

        assert_eq!(
            cached_trial_availability_from_json(&raw, "device-a", now),
            Some((true, false)),
            "a fresh cache for this device avoids another trial-status lookup"
        );
        assert_eq!(
            cached_trial_availability_from_json(&raw, "device-b", now),
            None,
            "a cache copied from another device must not be used"
        );
    }

    #[test]
    fn invalid_or_expired_trial_eligibility_cache_forces_a_normal_lookup() {
        let now = 1_000_000;
        let cache = TrialEligibilityCache {
            version: 2,
            device_hash: "device-a".to_string(),
            checked_at: now - DEFAULT_TRIAL_ELIGIBILITY_CACHE_TTL_SECONDS,
            ttl_seconds: DEFAULT_TRIAL_ELIGIBILITY_CACHE_TTL_SECONDS,
            available: true,
            recoverable: false,
        };

        assert_eq!(
            cached_trial_availability(&cache, "device-a", now),
            None,
            "the cache expires exactly at its TTL"
        );

        let mut future = cache.clone();
        future.checked_at = now + 1;
        assert_eq!(
            cached_trial_availability(&future, "device-a", now),
            None,
            "a future timestamp must not suppress a server lookup"
        );

        let mut invalid_ttl = cache.clone();
        invalid_ttl.checked_at = now - 1;
        invalid_ttl.ttl_seconds = 0;
        assert_eq!(
            cached_trial_availability(&invalid_ttl, "device-a", now),
            None,
            "an invalid TTL must not be trusted"
        );
        assert_eq!(
            cached_trial_availability_from_json("not JSON", "device-a", now),
            None,
            "a corrupt cache must fall back to the normal worker lookup"
        );
        let mut legacy = cache.clone();
        legacy.version = 1;
        legacy.checked_at = now - 1;
        legacy.available = false;
        assert_eq!(cached_trial_availability(&legacy, "device-a", now), None,
            "old negative cache entries cannot hide a recoverable trial");
        let mut recovery = legacy;
        recovery.version = 2;
        recovery.recoverable = true;
        assert_eq!(cached_trial_availability(&recovery, "device-a", now), Some((false, true)));
    }

    #[test]
    fn trial_eligibility_ttl_is_bounded_with_a_twelve_hour_default() {
        assert_eq!(bounded_trial_eligibility_cache_ttl(Some(43_200)), 43_200);
        assert_eq!(
            bounded_trial_eligibility_cache_ttl(None),
            DEFAULT_TRIAL_ELIGIBILITY_CACHE_TTL_SECONDS
        );
        assert_eq!(
            bounded_trial_eligibility_cache_ttl(Some(0)),
            DEFAULT_TRIAL_ELIGIBILITY_CACHE_TTL_SECONDS
        );
        assert_eq!(
            bounded_trial_eligibility_cache_ttl(Some(7 * 24 * 60 * 60)),
            DEFAULT_TRIAL_ELIGIBILITY_CACHE_TTL_SECONDS
        );
    }

    #[cfg(not(feature = "portable"))]
    #[test]
    fn trial_eligibility_recovery_matches_issuer_profile() {
        let response: WorkerTrialStatusResponse = serde_json::from_value(serde_json::json!({
            "ok": true, "available": false, "recoverable": true, "cacheTtlSeconds": 43200
        })).unwrap();
        let state = trial_availability_from_response(response).unwrap();
        assert!(!state.available);
        assert_eq!(state.recoverable, !cfg!(feature = "experimental-pq-licence"));
        let invalid: WorkerTrialStatusResponse = serde_json::from_value(serde_json::json!({
            "ok": true, "available": true, "recoverable": true
        })).unwrap();
        assert!(trial_availability_from_response(invalid).is_none());
        let required: WorkerTrialStatusResponse = serde_json::from_value(serde_json::json!({
            "ok": true, "available": true, "hybridRequired": true
        })).unwrap();
        let required = trial_availability_from_response(required).unwrap();
        assert!(required.hybrid_required);
        assert_eq!(required.available, cfg!(feature = "experimental-pq-licence"));
        let classical: WorkerTrialStatusResponse = serde_json::from_value(serde_json::json!({
            "ok": true, "available": true, "hybridRequired": false
        })).unwrap();
        assert_eq!(trial_availability_from_response(classical).unwrap().available,
            !cfg!(feature = "experimental-pq-licence"));
        let request = WorkerTrialRequest { device_hash: "device", app_id: APP_ID,
            app_version: "test", is_portable: false, hybrid_capable: cfg!(feature = "experimental-pq-licence"), trial_protocol: "recoverable-v3" };
        let request = serde_json::to_value(request).unwrap();
        assert_eq!(request["hybridCapable"], cfg!(feature = "experimental-pq-licence"));
        assert_eq!(request["trialProtocol"], "recoverable-v3");
    }

    #[cfg(feature = "experimental-pq-licence")]
    #[test]
    fn hybrid_refresh_requires_an_exact_service_confirmation() {
        assert!(confirm_hybrid_renewal_reply(&serde_json::json!({"renewed": true})).is_ok());
        for reply in [serde_json::json!({}), serde_json::json!({"renewed": false}),
            serde_json::json!({"renewed": true, "extra": true})] {
            assert!(confirm_hybrid_renewal_reply(&reply).is_err());
        }
    }

    #[test]
    fn hybrid_licence_deactivation_serializes_the_expected_request() {
        let request = WorkerDeactivateRequest {
            payload: "payload",
            signature: "signature",
            #[cfg(feature = "experimental-pq-licence")]
            hybrid: Some("{\"proof\":\"exact\"}"),
            device_hash: "device-a",
            app_id: APP_ID,
        };
        let serialized = serde_json::to_value(request).expect("serialize deactivation");
        #[cfg(feature = "experimental-pq-licence")]
        assert_eq!(serialized["hybrid"], "{\"proof\":\"exact\"}");
        #[cfg(not(feature = "experimental-pq-licence"))]
        assert!(serialized.get("hybrid").is_none());
    }

    #[test]
    fn background_paid_refresh_uses_the_persisted_four_hour_deadline() {
        let now = 1_000_000;
        let mut claims = trial_claims(now + 100_000);
        claims.plan = "pro".to_string();
        let mut cached = CachedLicense {
            token: SignedTokenEnvelope {
                payload: "payload".to_string(),
                signature: "signature".to_string(),
                hybrid: None,
            },
            last_verified_at: now - 1,
            seats_used: None,
            seat_limit: None,
        };

        assert!(!paid_license_refresh_is_due(&cached, &claims, now));
        cached.last_verified_at = now - LICENSE_SERVICE_REFRESH_INTERVAL_SECONDS;
        assert!(
            paid_license_refresh_is_due(&cached, &claims, now),
            "verification is due exactly four hours after the persisted check"
        );

        claims.plan = "trial".to_string();
        assert!(
            !paid_license_refresh_is_due(&cached, &claims, now),
            "trial tokens must never be sent to the paid refresh endpoint"
        );
        assert!(
            license_service_refresh_is_due(now + 1, now),
            "a future local verification timestamp must fail safe into a refresh"
        );
    }

    fn claims_json(device_hash: &str) -> String {
        // LicenseClaims has no #[serde(rename_all = "camelCase")] — field
        // names must match the Rust snake_case identifiers exactly.
        serde_json::json!({
            "license_id": "test-id",
            "device_hash": device_hash,
            "plan": "pro",
            "features": ["paid"],
            "iat": 1_000_000_u64,
            "exp": 9_999_999_999_u64,
            "license_exp": serde_json::Value::Null,
            "iss": serde_json::Value::Null,
            "sub": serde_json::Value::Null,
        })
        .to_string()
    }

    fn sign_payload(signing_key: &SigningKey, payload: &str) -> String {
        use ed25519_dalek::Signer;
        let sig = signing_key.sign(payload.as_bytes());
        URL_SAFE_NO_PAD.encode(sig.to_bytes())
    }

    fn worker_response(entitlement_revoked: bool, error: Option<&str>) -> WorkerTokenResponse {
        WorkerTokenResponse {
            ok: false,
            payload: Some("forged payload".to_string()),
            signature: Some("forged signature".to_string()),
            hybrid: None,
            error: error.map(str::to_string),
            entitlement_revoked,
            seats_used: Some(99),
            seat_limit: Some(0),
        }
    }

    #[test]
    fn every_worker_rejection_has_only_non_destructive_license_outcomes() {
        for entitlement_revoked in [false, true] {
            for error in [None, Some("arbitrary server error"), Some("lockdown")] {
                let response = worker_response(entitlement_revoked, error);
                let (clear_cache, message) = worker_rejection(&response, "fallback");

                assert_eq!(clear_cache, entitlement_revoked);
                if entitlement_revoked {
                    assert_eq!(message, "License entitlement has been revoked.");
                } else {
                    assert_eq!(message, error.unwrap_or("fallback"));
                }
            }
        }
    }

    #[test]
    fn licensing_frontend_has_no_path_to_lockdown() {
        let gate_source = include_str!("../../../src/components/LicenseGate.tsx");
        let backend_source = include_str!("../../../src/hooks/useBackend.ts");
        let payments_source = include_str!("payments.rs");

        assert!(
            !gate_source.contains("selfDestructApp")
                && !gate_source.contains("__KILL_SWITCH__")
                && !backend_source.contains("selfDestructApp")
                && !backend_source.contains("invoke<void>(\"lockdown\")")
                && !payments_source.contains("lockdown")
                && !payments_source.contains("uninstall")
                && !payments_source.contains("erase")
                && !payments_source.contains("shutdown"),
            "licensing and payment responses must only affect entitlements; they must never lock down or destroy a device"
        );
    }

    /// A cached license payload whose bytes were altered after signing (e.g. a
    /// tampered on-disk cache, or an attacker flipping the `plan`/`features`
    /// field in the JSON) must fail Ed25519 signature verification. If this
    /// ever passed, an attacker could hand-edit the cached license file to
    /// grant themselves arbitrary features.
    #[test]
    fn tampered_license_payload_fails_signature_verification() {
        let (signing_key, public_key_b64) = test_keypair();
        let payload = claims_json("device-abc");
        let signature = sign_payload(&signing_key, &payload);

        // Flip a single character in the signed payload after signing —
        // simulates an on-disk edit of the cached license JSON.
        let tampered_payload = payload.replacen("\"pro\"", "\"enterprise\"", 1);
        assert_ne!(
            tampered_payload, payload,
            "fixture must actually mutate the payload"
        );

        let result = parse_and_verify_claims(&tampered_payload, &signature, &public_key_b64);

        assert!(
            result.is_err(),
            "a tampered payload must fail signature verification, not silently parse"
        );
    }

    #[test]
    fn weak_licence_signing_key_cannot_authorize_claims() {
        // The identity point admits a trivial signature for any message unless
        // verification rejects small-order keys and R points.
        let mut weak_key = [0u8; 32];
        weak_key[0] = 1;
        let mut forged_signature = [0u8; 64];
        forged_signature[0] = 1;
        let key = base64::engine::general_purpose::STANDARD.encode(weak_key);
        let signature = base64::engine::general_purpose::STANDARD.encode(forged_signature);
        assert!(parse_and_verify_claims(&claims_json("device-abc"), &signature, &key).is_err());
    }

    #[test]
    fn worker_licence_classical_signature_remains_accepted() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../commander-svc/src/fixtures/workers-hybrid-licence.json"
        ))
        .unwrap();
        let claims = parse_and_verify_claims(
            fixture["payload"].as_str().unwrap(),
            fixture["signature"].as_str().unwrap(),
            fixture["publicClassical"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(claims.device_hash, "device-test");
    }

    /// A signature altered after being produced (e.g. corrupted cache, or an
    /// attacker's forged signature bytes) must fail verification against the
    /// original payload.
    #[test]
    fn tampered_license_signature_fails_verification() {
        let (signing_key, public_key_b64) = test_keypair();
        let payload = claims_json("device-abc");
        let mut signature = sign_payload(&signing_key, &payload);

        // Corrupt the signature by mutating its first base64 character.
        let first = signature.chars().next().unwrap();
        let replacement = if first == 'A' { 'B' } else { 'A' };
        signature.replace_range(0..1, &replacement.to_string());

        let result = parse_and_verify_claims(&payload, &signature, &public_key_b64);

        assert!(
            result.is_err(),
            "a corrupted signature must fail verification against the original payload"
        );
    }

    /// An entitlement payload signed by a DIFFERENT key than the one pinned
    /// in the build (option_env!/WINCMD_LICENSE_PUBLIC_KEY) must not be
    /// trusted — a valid-looking JSON payload with a plausible signature but
    /// the wrong signer must be rejected exactly like a missing signature.
    /// This is the core anti-forgery property: only the pinned key's
    /// signature grants trust, never the payload content alone.
    #[test]
    fn entitlement_signed_by_wrong_key_is_not_trusted() {
        let (signing_key, _public_key_b64) = test_keypair();
        let (_other_signing_key, other_public_key_b64) = test_keypair();
        let payload = claims_json("device-abc");
        let signature = sign_payload(&signing_key, &payload);

        // Verify against a DIFFERENT public key than the one that actually signed it.
        let result = parse_and_verify_claims(&payload, &signature, &other_public_key_b64);

        assert!(
            result.is_err(),
            "a payload signed by key A must not verify against key B's public key"
        );
    }

    /// A correctly signed, correctly keyed payload DOES verify — this is the
    /// control case proving the two failure tests above fail for the right
    /// reason (bad signature/wrong key), not because the harness is broken.
    #[test]
    fn correctly_signed_entitlement_verifies_and_round_trips_claims() {
        let (signing_key, public_key_b64) = test_keypair();
        let payload = claims_json("device-abc");
        let signature = sign_payload(&signing_key, &payload);

        let claims = parse_and_verify_claims(&payload, &signature, &public_key_b64)
            .expect("a correctly signed payload verified with the matching key must succeed");

        assert_eq!(claims.device_hash, "device-abc");
        assert_eq!(claims.plan, "pro");
        assert_eq!(claims.features, vec!["paid".to_string()]);
    }

    #[cfg(not(feature = "experimental-pq-licence"))]
    #[test]
    fn classical_client_rejects_hybrid_response_instead_of_ignoring_its_proof() {
        let (signing_key, public_key) = test_keypair();
        let payload = claims_json("device-abc");
        let token = SignedTokenEnvelope { signature: sign_payload(&signing_key, &payload), payload, hybrid: Some("unverified".into()) };
        assert!(verify_token_claims(&token, &public_key).is_err());
    }

    #[test]
    fn recovered_disk_probe_keeps_degraded_token_bound_to_same_motherboard() {
        let degraded_hash = hash_hardware_identity("board-a", "");

        assert!(device_hash_matches_parts(
            &degraded_hash,
            false,
            "board-a",
            "disk-a",
            None,
        ));
        assert!(!device_hash_matches_parts(
            &degraded_hash,
            false,
            "board-b",
            "disk-a",
            None,
        ));
    }

    #[test]
    fn recovered_motherboard_probe_keeps_degraded_token_bound_to_same_disk() {
        let degraded_hash = hash_hardware_identity("", "disk-a");

        assert!(device_hash_matches_parts(
            &degraded_hash,
            false,
            "board-a",
            "disk-a",
            None,
        ));
        assert!(!device_hash_matches_parts(
            &degraded_hash,
            false,
            "board-a",
            "disk-b",
            None,
        ));
    }

    #[test]
    fn device_binding_rejects_when_all_machine_identifiers_are_missing() {
        let degraded_hash = hash_hardware_identity("", "");

        assert!(!device_hash_matches_parts(
            &degraded_hash,
            false,
            "",
            "",
            None,
        ));
        assert!(!device_hash_matches_parts(
            &degraded_hash,
            true,
            "",
            "",
            None,
        ));
    }

    /// A public key that isn't exactly 32 bytes (e.g. corrupted build-time
    /// embed, or a minisign-formatted key pasted in by mistake) must be
    /// rejected with an error rather than panicking or silently truncating.
    #[test]
    fn malformed_public_key_is_rejected_not_trusted() {
        let (signing_key, _public_key_b64) = test_keypair();
        let payload = claims_json("device-abc");
        let signature = sign_payload(&signing_key, &payload);

        let bogus_key_b64 = URL_SAFE_NO_PAD.encode(b"too-short-key");
        let result = parse_and_verify_claims(&payload, &signature, &bogus_key_b64);

        assert!(
            result.is_err(),
            "a public key that doesn't decode to exactly 32 bytes must be rejected"
        );
    }

    /// A signature that isn't exactly 64 bytes must be rejected rather than
    /// panicking.
    #[test]
    fn malformed_signature_is_rejected_not_trusted() {
        let (_signing_key, public_key_b64) = test_keypair();
        let payload = claims_json("device-abc");
        let bogus_sig_b64 = URL_SAFE_NO_PAD.encode(b"too-short-signature");

        let result = parse_and_verify_claims(&payload, &bogus_sig_b64, &public_key_b64);

        assert!(
            result.is_err(),
            "a signature that doesn't decode to exactly 64 bytes must be rejected"
        );
    }

    // ── Trial-expiry regression (2026-07-10) ─────────────────────────────
    // current_features_raw() used to short-circuit on `load_trial().is_some()`
    // — the trial FILE'S mere existence, not its expiry — so a lapsed trial
    // kept every paid feature unlocked forever. The fix routes the
    // trial through the SAME verified-claims path a paid licence uses
    // (features_from_verified_claims), so it naturally stops granting
    // anything once the token's own `exp` claim (plus offline grace) has
    // passed. These tests exercise that pure decision function directly —
    // no real cached-license file or device-hash probe needed.

    fn trial_claims(exp: u64) -> LicenseClaims {
        LicenseClaims {
            license_id: Some("trial-device-x".to_string()),
            device_hash: "device-x".to_string(),
            plan: "trial".to_string(),
            base_features: vec![],
            service_features: vec!["paid".to_string()],
            service_exp: Some(exp),
            updates_entitled_until: Some(exp),
            features: vec!["paid".to_string()],
            iat: exp.saturating_sub(TRIAL_DURATION_SECONDS),
            exp,
            license_exp: Some(exp),
            iss: Some("wincommander-license-worker".to_string()),
            sub: Some("com.servalabs.wincommander".to_string()),
        }
    }


    #[test]
    fn expired_trial_token_never_uses_offline_grace() {
        let exp = 2_000_000_u64;
        let claims = trial_claims(exp);
        let last_verified_at = exp - 10; // verified shortly before expiry
        let now = exp + 100; // just past exp, well within the 7-day grace

        let features = features_from_verified_claims(&claims, last_verified_at, now);

        assert!(
            features.is_empty(),
            "a trial token must stop granting features exactly at its signed expiry"
        );
    }

    #[test]
    fn unexpired_trial_token_grants_all() {
        let exp = 2_000_000_u64;
        let claims = trial_claims(exp);
        let last_verified_at = claims.iat;
        let now = claims.iat + 1; // well before exp

        let features = features_from_verified_claims(&claims, last_verified_at, now);

        assert_eq!(features, vec!["paid".to_string()]);
    }

    #[test]
    fn permanent_paid_base_survives_an_expired_service_token() {
        let claims = LicenseClaims {
            license_id: Some("pro-lifetime".to_string()),
            device_hash: "device-x".to_string(),
            plan: "pro_lifetime".to_string(),
            base_features: vec!["paid".to_string()],
            service_features: vec![],
            service_exp: None,
            updates_entitled_until: None,
            features: vec![],
            iat: 1,
            exp: 2,
            license_exp: None,
            iss: None,
            sub: None,
        };
        assert_eq!(
            features_from_verified_claims(&claims, 2, 9_999_999),
            vec!["paid".to_string()]
        );
    }

    #[test]
    fn expired_investigator_service_falls_back_to_normal_pro() {
        let claims = LicenseClaims {
            license_id: Some("investigator".to_string()),
            device_hash: "device-x".to_string(),
            plan: "investigator".to_string(),
            base_features: vec!["paid".to_string()],
            service_features: vec!["advanced".to_string(), "netwall".to_string()],
            service_exp: Some(2_000),
            updates_entitled_until: Some(2_000),
            features: vec![],
            iat: 1,
            exp: 2,
            license_exp: Some(2_000),
            iss: None,
            sub: None,
        };
        assert_eq!(
            features_from_verified_claims(&claims, 2, 2_001),
            vec!["paid".to_string()]
        );
    }

    #[test]
    fn paid_update_coverage_honours_lifetime_and_exact_expiry() {
        let mut claims = trial_claims(2_000);
        claims.plan = "pro_lifetime".to_string();
        claims.updates_entitled_until = None;
        assert!(claims_allow_paid_update(&claims, 9_999_999));

        claims.plan = "pro_membership".to_string();
        claims.updates_entitled_until = Some(2_000);
        assert!(claims_allow_paid_update(&claims, 1_999));
        assert!(!claims_allow_paid_update(&claims, 2_000));
    }

    #[test]
    fn trial_update_coverage_never_outlives_the_signed_trial() {
        let claims = trial_claims(2_000);
        assert!(claims_allow_paid_update(&claims, 1_999));
        assert!(!claims_allow_paid_update(&claims, 2_000));
    }

    #[test]
    fn permanent_paid_fallback_does_not_grant_fleet_service() {
        let fallback = vec!["paid".to_string()];
        assert!(!feature_vector_has_service(&fallback, "fleet"));

        let active_fleet = vec!["paid".to_string(), "fleet".to_string()];
        assert!(feature_vector_has_service(&active_fleet, "fleet"));
    }
}
