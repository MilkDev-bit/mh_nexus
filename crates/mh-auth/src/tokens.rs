//! Tokens opacos, retos y códigos de recuperación.

use aes_gcm::aead::rand_core::RngCore;
use aes_gcm::aead::OsRng;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use sha2::{Digest, Sha256};

/// Alfabeto sin caracteres ambiguos (sin 0/O, 1/I/L) para códigos que la
/// persona copia a mano.
const HUMAN: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";

pub fn sha256(b: &[u8]) -> Vec<u8> {
    Sha256::digest(b).to_vec()
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    OsRng.fill_bytes(&mut b);
    b
}

/// Token opaco de 256 bits (base64url) y su SHA-256, que es lo único que
/// se guarda.
pub fn opaque_token() -> (String, Vec<u8>) {
    let t = URL_SAFE_NO_PAD.encode(random_bytes::<32>());
    let h = sha256(t.as_bytes());
    (t, h)
}

fn human_chars(n: usize) -> String {
    // Rechazo de muestras para que cada carácter sea uniforme.
    let limit = 256 - (256 % HUMAN.len());
    let mut out = String::with_capacity(n);
    while out.len() < n {
        for b in random_bytes::<32>() {
            if (b as usize) < limit && out.len() < n {
                out.push(HUMAN[b as usize % HUMAN.len()] as char);
            }
        }
    }
    out
}

/// `XXXXX-XXXXX`: 10 caracteres de 31 símbolos ≈ 49.5 bits.
pub fn recovery_code() -> String {
    let s = human_chars(10);
    format!("{}-{}", &s[..5], &s[5..])
}

/// Normaliza lo que la persona escribe (minúsculas, espacios, guiones).
pub fn normalize_code(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

pub fn recovery_hash(code: &str) -> Vec<u8> {
    sha256(format!("mh-nexus/recovery/v1/{}", normalize_code(code)).as_bytes())
}

/// Contraseña temporal para un alta: 4 grupos de 4 (≈ 79 bits).
pub fn temporary_password() -> String {
    let s = human_chars(16);
    format!("{}-{}-{}-{}", &s[..4], &s[4..8], &s[8..12], &s[12..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_have_the_expected_shape() {
        let c = recovery_code();
        assert_eq!(c.len(), 11);
        assert_eq!(&c[5..6], "-");
        assert!(c
            .chars()
            .filter(|c| *c != '-')
            .all(|c| HUMAN.contains(&(c as u8))));
        assert_eq!(
            recovery_hash(&c),
            recovery_hash(&c.to_lowercase().replace('-', " "))
        );
        assert_ne!(recovery_code(), recovery_code());
        let (t, h) = opaque_token();
        assert!(t.len() >= 43);
        assert_eq!(h, sha256(t.as_bytes()));
        assert_eq!(temporary_password().len(), 19);
    }
}
