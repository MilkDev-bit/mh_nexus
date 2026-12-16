//! Cifrado de secretos de conector con AES-256-GCM.
//!
//! La llave maestra vive fuera de la base (`MH_CONNECTOR_MASTER_KEY`, 32
//! bytes en hex). El AAD liga cada secreto a su empresa y a su `key_id`:
//! copiar el cifrado a otra fila u otra empresa lo vuelve indescifrable.

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use mh_core::CompanyId;

/// Bytes aleatorios del secreto HMAC entregado al otro sistema.
pub const SECRET_BYTES: usize = 32;

pub struct MasterKey(Aes256Gcm);

impl std::fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MasterKey(**)")
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CryptoError {
    #[error("la llave maestra debe ser 64 caracteres hex (32 bytes)")]
    BadMasterKey,
    #[error("no se pudo cifrar o descifrar")]
    Aead,
}

impl MasterKey {
    pub fn from_hex(s: &str) -> Result<Self, CryptoError> {
        let bytes = hex::decode(s.trim()).map_err(|_| CryptoError::BadMasterKey)?;
        if bytes.len() != 32 || bytes.iter().all(|b| *b == 0) {
            return Err(CryptoError::BadMasterKey);
        }
        Ok(Self(Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&bytes))))
    }

    fn aad(company: CompanyId, key_id: &str) -> Vec<u8> {
        let mut v = company.0.as_bytes().to_vec();
        v.extend_from_slice(key_id.as_bytes());
        v
    }

    /// Devuelve `(nonce, ciphertext)`.
    pub fn seal(
        &self,
        company: CompanyId,
        key_id: &str,
        secret: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), CryptoError> {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let aad = Self::aad(company, key_id);
        let ct = self
            .0
            .encrypt(
                &nonce,
                Payload {
                    msg: secret,
                    aad: &aad,
                },
            )
            .map_err(|_| CryptoError::Aead)?;
        Ok((nonce.to_vec(), ct))
    }

    pub fn open(
        &self,
        company: CompanyId,
        key_id: &str,
        nonce: &[u8],
        ct: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        if nonce.len() != 12 {
            return Err(CryptoError::Aead);
        }
        let aad = Self::aad(company, key_id);
        self.0
            .decrypt(Nonce::from_slice(nonce), Payload { msg: ct, aad: &aad })
            .map_err(|_| CryptoError::Aead)
    }
}

/// Bytes aleatorios del sistema operativo.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    use aes_gcm::aead::rand_core::RngCore;
    let mut b = [0u8; N];
    OsRng.fill_bytes(&mut b);
    b
}

/// `ck_` + 24 caracteres base64url: identificador PÚBLICO de la llave.
pub fn new_key_id() -> String {
    format!("ck_{}", URL_SAFE_NO_PAD.encode(random_bytes::<18>()))
}

/// Secreto HMAC: se muestra una sola vez con prefijo `whsec_`.
pub fn new_secret() -> [u8; SECRET_BYTES] {
    random_bytes::<SECRET_BYTES>()
}

pub fn encode_secret(secret: &[u8]) -> String {
    format!("whsec_{}", URL_SAFE_NO_PAD.encode(secret))
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    const K: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    #[test]
    fn roundtrip_and_binding() {
        let mk = MasterKey::from_hex(K).expect("llave");
        let a = CompanyId(Uuid::new_v4());
        let b = CompanyId(Uuid::new_v4());
        let (n, ct) = mk
            .seal(a, "ck_aaaaaaaaaaaaaaaaaaaa", b"secreto")
            .expect("seal");
        assert_eq!(
            mk.open(a, "ck_aaaaaaaaaaaaaaaaaaaa", &n, &ct)
                .expect("open"),
            b"secreto"
        );
        // Otra empresa u otro key_id: no descifra.
        assert_eq!(
            mk.open(b, "ck_aaaaaaaaaaaaaaaaaaaa", &n, &ct),
            Err(CryptoError::Aead)
        );
        assert_eq!(
            mk.open(a, "ck_bbbbbbbbbbbbbbbbbbbb", &n, &ct),
            Err(CryptoError::Aead)
        );
        // Otra llave maestra: no descifra.
        let other = MasterKey::from_hex(&K.replace("1f", "ff")).expect("llave");
        assert_eq!(
            other.open(a, "ck_aaaaaaaaaaaaaaaaaaaa", &n, &ct),
            Err(CryptoError::Aead)
        );
    }

    #[test]
    fn rejects_weak_master_keys() {
        assert!(MasterKey::from_hex("abcd").is_err());
        assert!(MasterKey::from_hex(&"00".repeat(32)).is_err());
        assert!(MasterKey::from_hex(&"zz".repeat(32)).is_err());
    }

    #[test]
    fn key_ids_match_db_check() {
        let id = new_key_id();
        assert!(id.starts_with("ck_") && id.len() == 27, "{id}");
        assert!(id[3..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }
}
