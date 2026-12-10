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
        .and_then(|v| parse_retry_after(v, now_unix() as i64));
    let body = read_license_response::<serde_json::Value>(response).await.ok();
    let payload = match classify_answer(status, header_retry, body.as_ref()) {
        Ok(payload) => payload,
        Err(reply) => return reply,
    };
    save_verified_activation(payload, &public_key, &device_hash).await
}

/// `Retry-After` as seconds to wait: a number of seconds, or an HTTP-date (counted from `now_unix`;
/// a date already past means 0). A number too large for `u32` saturates, so the caller's cap
/// (and jitter) applies instead of the header being ignored.
#[cfg_attr(feature = "experimental-pq-licence", allow(dead_code))] // the hybrid build activates through the service verb
fn parse_retry_after(value: &str, now_unix: i64) -> Option<u32> {
    let value = value.trim();
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        return Some(value.parse::<u64>().map_or(u32::MAX, |secs| u32::try_from(secs).unwrap_or(u32::MAX)));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    Some(u32::try_from((date.timestamp() - now_unix).max(0)).unwrap_or(u32::MAX))
}

/// What one activation answer means, from the HTTP status, the `Retry-After` header and the body
/// (`None` = no readable JSON). `Ok` is a worker success that still has to be verified and saved;
/// `Err` is the final reply.
///
/// Only a body with a boolean `ok` is a worker answer, so only then are its `code` and `reason`
/// trusted. Anything else that is not a success (a gateway `503 {"error":...}`, a proxy
/// `429 {"message":...}`, a bare `401`) is classified by its HTTP status alone: a refusal with no
/// code, which never reads as a rejected key.
#[cfg_attr(feature = "experimental-pq-licence", allow(dead_code))] // the hybrid build activates through the service verb
fn classify_answer(status: u16, header_retry: Option<u32>, body: Option<&serde_json::Value>) -> Result<WorkerTokenResponse, ActivateReply> {
    let success = (200..300).contains(&status);
    let worker_body = body.filter(|b| b.get("ok").is_some_and(serde_json::Value::is_boolean));
    let Some(body) = worker_body else {
        return Err(if success { ActivateReply::LocalFailure } else { ActivateReply::Refused { status, code: None, reason: None, retry_after_secs: header_retry } });
    };
    let text = |name: &str| body.get(name).and_then(|v| v.as_str()).map(str::to_string);
    let Ok(payload) = serde_json::from_value::<WorkerTokenResponse>(body.clone()) else {
        return Err(ActivateReply::LocalFailure);
    };
    if !payload.ok || !success {
        let body_retry = body.get("retryAfterSeconds").and_then(|v| v.as_u64()).and_then(|v| u32::try_from(v).ok());
        return Err(ActivateReply::Refused { status, code: text("code"), reason: text("reason"), retry_after_secs: header_retry.or(body_retry) });
    }
    Ok(payload)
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

    fn answer(status: u16, body: Option<serde_json::Value>, header: Option<u32>) -> Result<(), ActivateReply> {
        classify_answer(status, header, body.as_ref()).map(|_| ())
    }

    fn refused(status: u16, code: Option<&str>, reason: Option<&str>, retry: Option<u32>) -> ActivateReply {
        ActivateReply::Refused { status, code: code.map(Into::into), reason: reason.map(Into::into), retry_after_secs: retry }
    }

    #[test]
    fn a_gateway_503_without_an_ok_field_is_a_refusal_by_status_not_a_local_save_failure() {
        let body = serde_json::json!({"error": "Service Unavailable"});
        assert_eq!(answer(503, Some(body), None), Err(refused(503, None, None, None)));
    }

    #[test]
    fn a_proxy_429_without_an_ok_field_keeps_its_retry_after_header() {
        let body = serde_json::json!({"message": "Too Many Requests"});
        assert_eq!(answer(429, Some(body), Some(120)), Err(refused(429, None, None, Some(120))));
    }

    #[test]
    fn a_bare_proxy_401_is_never_read_as_the_workers_rejected_code() {
        for body in [serde_json::json!({"error": "Unauthorized"}), serde_json::json!({"code": "rejected", "reason": "invalid_key"})] {
            assert_eq!(answer(401, Some(body), None), Err(refused(401, None, None, None)));
        }
    }

    #[test]
    fn a_worker_answer_still_carries_its_code_reason_and_body_retry() {
        let body = serde_json::json!({"ok": false, "code": "rejected", "reason": "revoked", "retryAfterSeconds": 60});
        assert_eq!(answer(401, Some(body), None), Err(refused(401, Some("rejected"), Some("revoked"), Some(60))));
        let body = serde_json::json!({"ok": false, "code": "rate_limited", "retryAfterSeconds": 60});
        assert_eq!(answer(429, Some(body), Some(90)), Err(refused(429, Some("rate_limited"), None, Some(90))), "the header wins over the body");
    }

    #[test]
    fn a_success_status_without_a_worker_answer_is_still_a_local_failure() {
        assert_eq!(answer(200, Some(serde_json::json!({"hello": 1})), None), Err(ActivateReply::LocalFailure));
        assert_eq!(answer(200, None, None), Err(ActivateReply::LocalFailure));
        assert_eq!(answer(502, None, None), Err(refused(502, None, None, None)));
    }

    #[test]
    fn retry_after_accepts_seconds_or_an_http_date_and_saturates_a_hostile_number() {
        let now = 784_111_777; // Sun, 06 Nov 1994 08:49:37 GMT
        assert_eq!(parse_retry_after(" 120 ", now), Some(120));
        assert_eq!(parse_retry_after("Sun, 06 Nov 1994 08:51:37 GMT", now), Some(120));
        assert_eq!(parse_retry_after("Sun, 06 Nov 1994 08:00:00 GMT", now), Some(0), "a date in the past means now");
        assert_eq!(parse_retry_after("99999999999999", now), Some(u32::MAX));
        assert_eq!(parse_retry_after("soon", now), None);
        assert_eq!(parse_retry_after("-5", now), None);
    }
}
