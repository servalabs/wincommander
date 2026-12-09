// SPDX-License-Identifier: AGPL-3.0-or-later
// LANE 2 additions to license.rs (child module, so it reuses the private verify/save helpers):
// key-file activation that keeps the HTTP status, worker `code`, `reason` and `Retry-After`, a
// paid-only "already licensed" test, and the removal marker. Never replaces a valid paid licence.

use super::*;
use crate::rollout_provision::markers::{rollout_dir, RemovedMarker, REMOVED_MARKER_FILE};
use crate::rollout_provision::ports::ActivateReply;

/// A verified, device-bound PAID licence is cached. A trial is not one: provisioning may still
/// activate the key on a PC that is on a trial.
pub(crate) fn holds_paid_licence() -> bool {
    let Ok((_, public_key)) = get_config() else { return false };
    let Ok(Some(cached)) = load_cached_license() else { return false };
    let Ok(claims) = verify_token_claims(&cached.token, &public_key) else { return false };
    cache_history_verified(&cached)
        && device_hash_matches(&claims.device_hash)
        && claims_are_active_paid(&claims, cached.last_verified_at, now_unix())
}

/// Pure part of the test above. A trial token also carries the "paid" feature, so the plan decides.
fn claims_are_active_paid(claims: &LicenseClaims, last_verified_at: u64, now: u64) -> bool {
    claims.plan != "trial" && features_from_verified_claims(claims, last_verified_at, now).iter().any(|f| f == "paid")
}

pub(crate) fn record_licence_removed() {
    let marker = RemovedMarker { schema_version: 1, removed_at: now_unix() as i64 };
    let Ok(bytes) = serde_json::to_vec_pretty(&marker) else { return };
    // The marker is only read back when an administrator owns it and its folder.
    #[cfg(windows)]
    if let Ok(dir) = crate::rollout_provision::protected_fs::ensure_rollout_dir() {
        let _ = crate::rollout_provision::protected_fs::write_plain(
            &mut crate::rollout_provision::protected_fs::RealFs,
            &dir,
            REMOVED_MARKER_FILE,
            &bytes,
            atomic_write,
        );
    }
    #[cfg(not(windows))]
    if let Ok(dir) = rollout_dir() {
        if fs::create_dir_all(&dir).is_ok() {
            let _ = atomic_write(&dir.join(REMOVED_MARKER_FILE), &bytes);
        }
    }
}

pub(crate) fn clear_licence_removed() {
    if let Ok(dir) = rollout_dir() {
        let _ = fs::remove_file(dir.join(REMOVED_MARKER_FILE));
    }
}

/// `--proxy` is the only way a SYSTEM task reaches the server through a proxy: SYSTEM has no
/// per-user WinINet proxy and reqwest does not read the WinHTTP one. The licence transport stays
/// TLS 1.3 with X25519MLKEM768 only, so a TLS-inspecting proxy shows up as "unreachable".
#[cfg_attr(feature = "experimental-pq-licence", allow(dead_code))] // the hybrid build activates through the service verb
fn provision_client(proxy: Option<&str>) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder();
    if let Some(url) = proxy {
        builder = builder.proxy(reqwest::Proxy::all(url).map_err(|_| "proxy".to_string())?);
    }
    crate::net::configure_required_hybrid_client(builder, crate::net::required_hybrid_tls_config()?)
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| "client".to_string())
}

pub(crate) async fn activate_for_provision(key: &str, proxy: Option<&str>) -> ActivateReply {
    #[cfg(all(windows, feature = "experimental-pq-licence"))]
    {
        let _ = proxy;
        let reply = crate::svc_client::call(wincmd_shared::svc::ACTIVATE_HYBRID_LICENSE_VERB, serde_json::json!({"licenseKey": key})).await;
        return if matches!(reply, Ok(v) if v == serde_json::json!({"activated": true})) { ActivateReply::Activated } else { ActivateReply::LocalFailure };
    }
    #[cfg(not(all(windows, feature = "experimental-pq-licence")))]
    {
        activate_classical(key, proxy).await
    }
}

#[cfg(not(all(windows, feature = "experimental-pq-licence")))]
async fn activate_classical(key: &str, proxy: Option<&str>) -> ActivateReply {
    let Ok((api_base, public_key)) = get_config() else { return ActivateReply::LocalFailure };
    let Ok(client) = provision_client(proxy) else { return ActivateReply::LocalFailure };
    let device_hash = current_device_hash();
    let request = WorkerActivateRequest {
        license_key: key,
        device_hash: &device_hash,
        app_id: APP_ID,
        app_version: env!("CARGO_PKG_VERSION"),
        is_portable: is_portable_os(),
    };
    let Ok(response) = client.post(format!("{api_base}/license/activate")).json(&request).send().await else {
        return ActivateReply::Unreachable;
    };
    let status = response.status().as_u16();
    let header_retry = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u32>().ok());
    let Ok(body) = read_license_response::<serde_json::Value>(response).await else {
        return if (200..300).contains(&status) {
            ActivateReply::LocalFailure
        } else {
            ActivateReply::Refused { status, code: None, reason: None, retry_after_secs: header_retry }
        };
    };
    let text = |name: &str| body.get(name).and_then(|v| v.as_str()).map(str::to_string);
    let Ok(payload) = serde_json::from_value::<WorkerTokenResponse>(body.clone()) else {
        return ActivateReply::LocalFailure;
    };
    if !payload.ok || !(200..300).contains(&status) {
        let body_retry = body.get("retryAfterSeconds").and_then(|v| v.as_u64()).and_then(|v| u32::try_from(v).ok());
        return ActivateReply::Refused { status, code: text("code"), reason: text("reason"), retry_after_secs: header_retry.or(body_retry) };
    }
    save_verified_activation(payload, &public_key, &device_hash).await
}

#[cfg(not(all(windows, feature = "experimental-pq-licence")))]
async fn save_verified_activation(payload: WorkerTokenResponse, public_key: &str, device_hash: &str) -> ActivateReply {
    let (Some(signed_payload), Some(signature)) = (payload.payload, payload.signature) else { return ActivateReply::LocalFailure };
    let token = SignedTokenEnvelope { payload: signed_payload, signature, hybrid: payload.hybrid };
    match verify_token_claims(&token, public_key) {
        Ok(claims) if claims.device_hash == device_hash => {}
        _ => return ActivateReply::LocalFailure,
    }
    let cached = CachedLicense { token, last_verified_at: now_unix(), seats_used: payload.seats_used, seat_limit: payload.seat_limit };
    match save_cached_license(&cached).await {
        Ok(()) => ActivateReply::Activated,
        Err(_) => ActivateReply::LocalFailure,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn claims(plan: &str, exp: u64) -> LicenseClaims {
        LicenseClaims {
            license_id: None,
            device_hash: "d".into(),
            plan: plan.into(),
            base_features: Vec::new(),
            service_features: Vec::new(),
            service_exp: None,
            updates_entitled_until: None,
            features: vec!["paid".into()],
            iat: NOW - 100,
            exp,
            license_exp: None,
            iss: None,
            sub: None,
        }
    }

    #[test]
    fn an_active_trial_is_not_a_paid_licence_so_the_key_still_activates() {
        assert!(!claims_are_active_paid(&claims("trial", NOW + 3600), NOW - 10, NOW));
    }

    #[test]
    fn an_active_paid_licence_counts_and_one_within_the_offline_grace_still_counts() {
        assert!(claims_are_active_paid(&claims("pro", NOW + 3600), NOW - 10, NOW));
        assert!(claims_are_active_paid(&claims("pro", NOW - 60), NOW - 3600, NOW));
    }

    #[test]
    fn an_expired_paid_token_outside_the_grace_window_does_not_count() {
        assert!(!claims_are_active_paid(&claims("pro", NOW - 60), NOW - OFFLINE_GRACE_SECONDS - 1, NOW));
    }

    #[test]
    fn a_split_feature_paid_licence_counts_through_its_permanent_base_rights() {
        let mut split = claims("pro", NOW - 60);
        split.features.clear();
        split.base_features = vec!["paid".into()];
        assert!(claims_are_active_paid(&split, NOW - 10, NOW));
    }
}
