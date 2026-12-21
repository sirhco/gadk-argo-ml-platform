use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

const SIGNATURE_PREFIX: &str = "v1=";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    MissingHeader,
    InvalidFormat,
    ExpiredTimestamp,
    FutureTimestamp,
    SignatureMismatch,
}

impl VerifyError {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::MissingHeader => "missing_header",
            Self::InvalidFormat => "invalid_format",
            Self::ExpiredTimestamp => "expired_timestamp",
            Self::FutureTimestamp => "future_timestamp",
            Self::SignatureMismatch => "mismatch",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Verifier {
    primary_secret: Vec<u8>,
    secondary_secret: Option<Vec<u8>>,
    replay_window_secs: i64,
}

impl Verifier {
    pub fn new(
        primary: impl Into<Vec<u8>>,
        secondary: Option<Vec<u8>>,
        replay_window_secs: i64,
    ) -> Self {
        Self {
            primary_secret: primary.into(),
            secondary_secret: secondary.filter(|s| !s.is_empty()),
            replay_window_secs,
        }
    }

    pub fn verify(
        &self,
        timestamp_header: &str,
        signature_header: &str,
        body: &[u8],
        now_unix: i64,
    ) -> Result<(), VerifyError> {
        let ts_str = timestamp_header.trim();
        let sig_str = signature_header.trim();
        if ts_str.is_empty() || sig_str.is_empty() {
            return Err(VerifyError::MissingHeader);
        }

        let ts_val: i64 = ts_str.parse().map_err(|_| VerifyError::InvalidFormat)?;
        let hex_digest = sig_str
            .strip_prefix(SIGNATURE_PREFIX)
            .ok_or(VerifyError::InvalidFormat)?;
        let provided = hex::decode(hex_digest).map_err(|_| VerifyError::InvalidFormat)?;
        if provided.len() != 32 {
            return Err(VerifyError::InvalidFormat);
        }

        if now_unix.saturating_sub(ts_val) > self.replay_window_secs {
            return Err(VerifyError::ExpiredTimestamp);
        }
        if ts_val.saturating_sub(now_unix) > self.replay_window_secs {
            return Err(VerifyError::FutureTimestamp);
        }

        if verify_mac(&self.primary_secret, ts_str, body, &provided) {
            return Ok(());
        }
        if self
            .secondary_secret
            .as_deref()
            .is_some_and(|sec| verify_mac(sec, ts_str, body, &provided))
        {
            return Ok(());
        }
        Err(VerifyError::SignatureMismatch)
    }
}

fn verify_mac(secret: &[u8], timestamp: &str, body: &[u8], provided: &[u8]) -> bool {
    let Ok(mut mac) = HmacSha256::new_from_slice(secret) else {
        return false;
    };
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    let expected = mac.finalize().into_bytes();
    bool::from(expected.as_slice().ct_eq(provided))
}

pub fn compute_signature(secret: &str, timestamp: &str, body: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key size");
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    format!(
        "{SIGNATURE_PREFIX}{}",
        hex::encode(mac.finalize().into_bytes())
    )
}

pub fn validate_idempotency_key(key: &str) -> Result<(), &'static str> {
    if key.is_empty() || key.len() > 128 {
        return Err("idempotency key length must be in 1..=128");
    }
    if !key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    {
        return Err("idempotency key contains invalid characters");
    }
    Ok(())
}

pub fn payload_hash(body: &[u8]) -> String {
    let digest = Sha256::digest(body);
    hex::encode(digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_primary_and_secondary_rotation_secrets() {
        let v = Verifier::new("primary", Some(b"secondary".to_vec()), 300);
        let body = br#"{"event_id":"evt-1"}"#;
        let ts = "1734000000";
        assert!(
            v.verify(
                ts,
                &compute_signature("primary", ts, body),
                body,
                1734000050
            )
            .is_ok()
        );
        assert!(
            v.verify(
                ts,
                &compute_signature("secondary", ts, body),
                body,
                1734000050
            )
            .is_ok()
        );
    }

    #[test]
    fn rejects_expired_future_and_tampered_signatures() {
        let v = Verifier::new("primary", None, 300);
        let body = br#"{"event_id":"evt-2"}"#;
        let sig_old = compute_signature("primary", "1734000000", body);
        assert_eq!(
            v.verify("1734000000", &sig_old, body, 1734000301),
            Err(VerifyError::ExpiredTimestamp)
        );
        assert_eq!(
            v.verify(
                "1734000601",
                &compute_signature("primary", "1734000601", body),
                body,
                1734000300
            ),
            Err(VerifyError::FutureTimestamp)
        );
        assert_eq!(
            v.verify(
                "1734000300",
                &compute_signature("wrong", "1734000300", body),
                body,
                1734000300
            ),
            Err(VerifyError::SignatureMismatch)
        );
    }

    #[test]
    fn rejects_extreme_i64_timestamps_without_overflow() {
        let v = Verifier::new("primary", None, 300);
        let body = br#"{"event_id":"evt-extreme"}"#;

        let min_ts = i64::MIN.to_string();
        let min_sig = compute_signature("primary", &min_ts, body);
        assert_eq!(
            v.verify(&min_ts, &min_sig, body, 1_734_000_000),
            Err(VerifyError::ExpiredTimestamp)
        );

        let max_ts = i64::MAX.to_string();
        let max_sig = compute_signature("primary", &max_ts, body);
        assert_eq!(
            v.verify(&max_ts, &max_sig, body, 1_734_000_000),
            Err(VerifyError::FutureTimestamp)
        );
    }
}
