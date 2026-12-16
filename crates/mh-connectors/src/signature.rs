//! Firma de webhooks: `X-MH-Signature: v1=<hex(HMAC-SHA256(secreto, "<ts>.<cuerpo>"))>`
//! con `X-MH-Timestamp` en segundos Unix. Se rechaza fuera de una ventana de
//! 5 minutos (anti-replay junto con la idempotencia por `event_id`).

use hmac::{Hmac, Mac};
use sha2::Sha256;

pub const TOLERANCE_SECS: i64 = 300;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum SignatureError {
    #[error("timestamp inválido")]
    BadTimestamp,
    #[error("fuera de la ventana de tiempo")]
    Stale,
    #[error("firma con formato inválido")]
    Malformed,
    #[error("firma no coincide")]
    Mismatch,
}

fn mac(secret: &[u8], ts: &str, body: &[u8]) -> Hmac<Sha256> {
    // HMAC acepta llaves de cualquier longitud: no falla.
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(secret).unwrap_or_else(|_| unreachable!());
    m.update(ts.as_bytes());
    m.update(b".");
    m.update(body);
    m
}

/// Firma (la usan las pruebas y los sistemas emisores de ejemplo).
pub fn sign(secret: &[u8], ts: i64, body: &[u8]) -> String {
    format!(
        "v1={}",
        hex::encode(mac(secret, &ts.to_string(), body).finalize().into_bytes())
    )
}

/// Verifica en tiempo constante. `now` en segundos Unix.
pub fn verify(
    secret: &[u8],
    ts_header: &str,
    sig_header: &str,
    body: &[u8],
    now: i64,
) -> Result<(), SignatureError> {
    if ts_header.is_empty()
        || ts_header.len() > 12
        || !ts_header.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(SignatureError::BadTimestamp);
    }
    let ts: i64 = ts_header
        .parse()
        .map_err(|_| SignatureError::BadTimestamp)?;
    if (now - ts).abs() > TOLERANCE_SECS {
        return Err(SignatureError::Stale);
    }
    let hexsig = sig_header
        .strip_prefix("v1=")
        .ok_or(SignatureError::Malformed)?;
    if hexsig.len() != 64 {
        return Err(SignatureError::Malformed);
    }
    let expected = hex::decode(hexsig).map_err(|_| SignatureError::Malformed)?;
    mac(secret, ts_header, body)
        .verify_slice(&expected)
        .map_err(|_| SignatureError::Mismatch)
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &[u8] = b"0123456789abcdef0123456789abcdef";

    #[test]
    fn valid_signature_passes() {
        let sig = sign(S, 1_000_000, b"{}");
        assert_eq!(verify(S, "1000000", &sig, b"{}", 1_000_100), Ok(()));
    }

    #[test]
    fn tampering_and_replay_fail() {
        let sig = sign(S, 1_000_000, b"{\"a\":1}");
        assert_eq!(
            verify(S, "1000000", &sig, b"{\"a\":2}", 1_000_000),
            Err(SignatureError::Mismatch)
        );
        assert_eq!(
            verify(b"otro", "1000000", &sig, b"{\"a\":1}", 1_000_000),
            Err(SignatureError::Mismatch)
        );
        // El timestamp va firmado: cambiarlo invalida la firma.
        assert_eq!(
            verify(S, "1000001", &sig, b"{\"a\":1}", 1_000_000),
            Err(SignatureError::Mismatch)
        );
        assert_eq!(
            verify(S, "1000000", &sig, b"{\"a\":1}", 1_000_301),
            Err(SignatureError::Stale)
        );
        assert_eq!(
            verify(S, "1000000", &sig, b"{\"a\":1}", 999_699),
            Err(SignatureError::Stale)
        );
    }

    #[test]
    fn malformed_headers_fail() {
        let sig = sign(S, 1, b"");
        assert_eq!(
            verify(S, "-1", &sig, b"", 1),
            Err(SignatureError::BadTimestamp)
        );
        assert_eq!(
            verify(S, "", &sig, b"", 1),
            Err(SignatureError::BadTimestamp)
        );
        assert_eq!(
            verify(S, "1", &sig[3..], b"", 1),
            Err(SignatureError::Malformed)
        );
        assert_eq!(
            verify(S, "1", "v1=zz", b"", 1),
            Err(SignatureError::Malformed)
        );
    }
}
