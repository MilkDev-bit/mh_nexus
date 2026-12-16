//! Cifrado del secreto TOTP con AES-256-GCM. La llave vive fuera de la base
//! (`MH_AUTH_MASTER_KEY`, 32 bytes en hex) y el AAD liga el cifrado a su
//! usuario: copiarlo a otra cuenta lo vuelve indescifrable.

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use uuid::Uuid;

pub struct AuthKey(Aes256Gcm);

impl std::fmt::Debug for AuthKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AuthKey(**)")
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum KeyError {
    #[error("la llave debe ser 64 caracteres hex (32 bytes) y no todo ceros")]
    BadKey,
}

fn aad(user: Uuid) -> Vec<u8> {
    let mut v = b"mh-nexus/totp/v1/".to_vec();
    v.extend_from_slice(user.as_bytes());
    v
}

impl AuthKey {
    pub fn from_hex(s: &str) -> Result<Self, KeyError> {
        let bytes = hex::decode(s.trim()).map_err(|_| KeyError::BadKey)?;
        if bytes.len() != 32 || bytes.iter().all(|b| *b == 0) {
            return Err(KeyError::BadKey);
        }
        Ok(Self(Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&bytes))))
    }

    /// Devuelve `(nonce, ciphertext)`.
    pub fn seal(&self, user: Uuid, secret: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let ct = self
            .0
            .encrypt(
                &nonce,
                Payload {
                    msg: secret,
                    aad: &aad(user),
                },
            )
            .ok()?;
        Some((nonce.to_vec(), ct))
    }

    pub fn open(&self, user: Uuid, nonce: &[u8], ct: &[u8]) -> Option<Vec<u8>> {
        if nonce.len() != 12 {
            return None;
        }
        self.0
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: ct,
                    aad: &aad(user),
                },
            )
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_is_bound_to_its_user() {
        let k = AuthKey::from_hex(&"ab".repeat(32)).expect("llave");
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let (n, ct) = k.seal(a, b"secreto").expect("cifra");
        assert_eq!(k.open(a, &n, &ct).as_deref(), Some(&b"secreto"[..]));
        assert!(
            k.open(b, &n, &ct).is_none(),
            "otra cuenta no puede descifrarlo"
        );
        assert!(AuthKey::from_hex(&"00".repeat(32)).is_err());
        assert!(AuthKey::from_hex("abcd").is_err());
    }
}
