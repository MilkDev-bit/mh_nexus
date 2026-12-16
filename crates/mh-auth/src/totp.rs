//! TOTP según RFC 6238 (HMAC-SHA1, 6 dígitos, pasos de 30 s), compatible
//! con Google Authenticator, Microsoft Authenticator, 1Password, etc.

use hmac::{Hmac, Mac};
use sha1::Sha1;

pub const STEP_SECONDS: i64 = 30;
pub const DIGITS: u32 = 6;
/// Pasos de tolerancia hacia atrás y hacia adelante (reloj desfasado).
pub const WINDOW: i64 = 1;
pub const SECRET_BYTES: usize = 20;

pub fn step_at(unix_seconds: i64) -> i64 {
    unix_seconds.div_euclid(STEP_SECONDS)
}

/// HOTP (RFC 4226) truncado a `digits`.
pub fn hotp(secret: &[u8], counter: u64, digits: u32) -> u32 {
    #[allow(clippy::expect_used)]
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("HMAC acepta cualquier longitud");
    mac.update(&counter.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let off = (h[h.len() - 1] & 0x0f) as usize;
    let bin = (u32::from(h[off] & 0x7f) << 24)
        | (u32::from(h[off + 1]) << 16)
        | (u32::from(h[off + 2]) << 8)
        | u32::from(h[off + 3]);
    bin % 10u32.pow(digits)
}

pub fn code_at(secret: &[u8], step: i64) -> String {
    format!(
        "{:0width$}",
        hotp(secret, step as u64, DIGITS),
        width = DIGITS as usize
    )
}

/// Comparación en tiempo constante para cadenas de igual longitud.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Devuelve el paso aceptado si `code` corresponde a algún paso dentro de
/// la ventana y es POSTERIOR a `last_step` (anti-reuso).
pub fn verify(secret: &[u8], code: &str, unix_seconds: i64, last_step: i64) -> Option<i64> {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if code.len() != DIGITS as usize || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let now = step_at(unix_seconds);
    let mut found = None;
    // Se recorre toda la ventana siempre (mismo tiempo acierte o no).
    for step in (now - WINDOW)..=(now + WINDOW) {
        let ok = ct_eq(code_at(secret, step).as_bytes(), code.as_bytes());
        if ok && step > last_step && found.is_none() {
            found = Some(step);
        }
    }
    found
}

pub fn encode_secret(secret: &[u8]) -> String {
    data_encoding::BASE32_NOPAD.encode(secret)
}

fn uri_escape(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// URI `otpauth://` para el código QR.
pub fn otpauth_uri(issuer: &str, account: &str, secret: &[u8]) -> String {
    format!(
        "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1&digits={}&period={}",
        uri_escape(issuer),
        uri_escape(account),
        encode_secret(secret),
        uri_escape(issuer),
        DIGITS,
        STEP_SECONDS
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vectores del apéndice B de RFC 6238 (SHA-1, 8 dígitos).
    #[test]
    fn rfc6238_vectors() {
        let k = b"12345678901234567890";
        for (t, expected) in [
            (59i64, 94_287_082u32),
            (1_111_111_109, 7_081_804),
            (1_111_111_111, 14_050_471),
            (1_234_567_890, 89_005_924),
            (2_000_000_000, 69_279_037),
            (20_000_000_000, 65_353_130),
        ] {
            assert_eq!(hotp(k, step_at(t) as u64, 8), expected, "t={t}");
        }
    }

    #[test]
    fn window_and_replay() {
        let k = b"12345678901234567890";
        let t = 1_234_567_890;
        let now = step_at(t);
        let code = code_at(k, now);
        assert_eq!(verify(k, &code, t, 0), Some(now));
        assert_eq!(verify(k, &code, t + 30, 0), Some(now), "un paso de desfase");
        assert_eq!(verify(k, &code, t + 90, 0), None, "fuera de ventana");
        assert_eq!(verify(k, &code, t, now), None, "ya usado");
        assert_eq!(verify(k, "12345", t, 0), None);
        assert_eq!(verify(k, "abcdef", t, 0), None);
        let spaced = format!("{} {}", &code[..3], &code[3..]);
        assert_eq!(verify(k, &spaced, t, 0), Some(now));
    }

    #[test]
    fn uri_is_well_formed() {
        let u = otpauth_uri("MH Nexus", "ana@mh.test", b"12345678901234567890");
        assert!(u.starts_with("otpauth://totp/MH%20Nexus:ana%40mh.test?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=MH%20Nexus"));
    }
}
