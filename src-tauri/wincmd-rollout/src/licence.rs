// SPDX-License-Identifier: AGPL-3.0-or-later
//! Licence error codes and retry timing.
//!
//! The licence worker adds a machine `code` to every `{"ok":false}` answer
//! (Lane 1). Clients trust the `code`, then fall back to the HTTP status.
//! HTTP 429 is NEVER "rejected": the server allows 5 activations per minute
//! per office IP, so a full office rolling out at once is rate limited by design.

use serde::{Deserialize, Serialize};

pub const ACTIVATIONS_PER_MINUTE_PER_IP: u32 = 5;
/// 80 PCs at 5 a minute need 16 minutes; stagger over 20.
pub const DEFAULT_STAGGER_SECS: u32 = 1200;
pub const RETRY_BASE_SECS: u32 = 60;
pub const RETRY_CAP_SECS: u32 = 900;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LicenceCode {
    /// Every seat on the key is in use. Needs an admin (raise seats or free one). Not automatic.
    SeatsFull,
    /// This device was transferred away from the key. Needs an admin. Not automatic.
    DeviceBlocked,
    /// The server says the key is invalid, expired, revoked or disputed. The ONLY
    /// code that writes the rejected marker. Manual retry by an administrator only.
    Rejected,
    /// HTTP 429. Retry later with jitter. Never rejected.
    RateLimited,
    /// Network failure, HTTP 408/425/5xx, abuse limiter unavailable. Retry later.
    Unavailable,
    /// HTTP 410, or "updated client required". Run the update step, then retry.
    ClientUpdateRequired,
    /// A 4xx the client cannot classify. Reported as failed, retried a few times,
    /// and NEVER written as rejected.
    Unclassified,
}

impl LicenceCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SeatsFull => "seats_full",
            Self::DeviceBlocked => "device_blocked",
            Self::Rejected => "rejected",
            Self::RateLimited => "rate_limited",
            Self::Unavailable => "unavailable",
            Self::ClientUpdateRequired => "client_update_required",
            Self::Unclassified => "unclassified",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Some(match code {
            "seats_full" => Self::SeatsFull,
            "device_blocked" => Self::DeviceBlocked,
            "rejected" => Self::Rejected,
            "rate_limited" => Self::RateLimited,
            // The worker labels every 5xx `server_error` (`decorateLicenceResponse`).
            "unavailable" | "server_error" => Self::Unavailable,
            "client_update_required" => Self::ClientUpdateRequired,
            _ => return None,
        })
    }

    /// Classify a worker answer: explicit `code` first, then the HTTP status.
    /// `status` 0 means no answer at all (transport failure).
    pub fn classify(status: u16, code: Option<&str>) -> Self {
        if let Some(known) = code.and_then(Self::from_code) {
            return known;
        }
        match status {
            0 | 408 | 425 | 500..=599 => Self::Unavailable,
            429 => Self::RateLimited,
            410 => Self::ClientUpdateRequired,
            _ => Self::Unclassified,
        }
    }

    /// Should the provisioning task simply try again later?
    pub const fn retry_later(self) -> bool {
        matches!(self, Self::RateLimited | Self::Unavailable | Self::ClientUpdateRequired | Self::Unclassified)
    }
}

/// Seconds to wait before attempt number `attempt` (0 = first retry).
/// `jitter` is a uniform random number in [0, 1); the result spans 0.5x to 1.5x
/// of the backoff so 80 PCs do not retry in step. `retry_after` is the server's
/// `Retry-After` in seconds when it sent one; the result is never shorter.
pub fn retry_delay_secs(attempt: u32, jitter: f64, retry_after: Option<u32>) -> u32 {
    let backoff = RETRY_BASE_SECS.saturating_mul(1u32 << attempt.min(4)).min(RETRY_CAP_SECS);
    let jittered = (f64::from(backoff) * (0.5 + jitter.clamp(0.0, 0.999_999))) as u32;
    jittered.max(retry_after.unwrap_or(0))
}

/// Delay before the very first activation, so a whole office does not start in the same minute.
pub fn initial_stagger_secs(jitter: f64, stagger_max_secs: u32) -> u32 {
    (f64::from(stagger_max_secs) * jitter.clamp(0.0, 0.999_999)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_429_is_never_rejected() {
        assert_eq!(LicenceCode::classify(429, None), LicenceCode::RateLimited);
        assert_eq!(LicenceCode::classify(429, Some("garbage")), LicenceCode::RateLimited);
        assert!(LicenceCode::RateLimited.retry_later());
    }

    #[test]
    fn only_an_explicit_code_can_say_rejected() {
        for status in [400, 401, 403, 404, 409] {
            assert_ne!(LicenceCode::classify(status, None), LicenceCode::Rejected);
        }
        assert_eq!(LicenceCode::classify(401, Some("rejected")), LicenceCode::Rejected);
        assert!(!LicenceCode::Rejected.retry_later());
        assert!(!LicenceCode::SeatsFull.retry_later());
    }

    #[test]
    fn transport_and_server_errors_retry() {
        assert_eq!(LicenceCode::classify(0, None), LicenceCode::Unavailable);
        assert_eq!(LicenceCode::classify(503, None), LicenceCode::Unavailable);
    }

    #[test]
    fn the_workers_server_error_code_is_unavailable_on_any_status() {
        assert_eq!(LicenceCode::from_code("server_error"), Some(LicenceCode::Unavailable));
        assert_eq!(LicenceCode::classify(503, Some("server_error")), LicenceCode::Unavailable);
        assert_eq!(LicenceCode::classify(400, Some("server_error")), LicenceCode::Unavailable);
        assert!(LicenceCode::classify(500, Some("server_error")).retry_later());
    }

    #[test]
    fn backoff_grows_is_capped_and_honours_retry_after() {
        assert!(retry_delay_secs(0, 0.0, None) >= 30);
        assert!(retry_delay_secs(10, 0.999, None) <= RETRY_CAP_SECS * 3 / 2);
        assert_eq!(retry_delay_secs(0, 0.0, Some(600)), 600);
    }

    #[test]
    fn code_strings_round_trip() {
        for c in [LicenceCode::SeatsFull, LicenceCode::DeviceBlocked, LicenceCode::Rejected, LicenceCode::RateLimited,
                  LicenceCode::Unavailable, LicenceCode::ClientUpdateRequired] {
            assert_eq!(LicenceCode::from_code(c.as_str()), Some(c));
        }
    }
}
