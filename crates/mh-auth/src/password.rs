//! Contraseñas: Argon2id (OWASP: m=19 MiB, t=2, p=1) y política NIST
//! SP 800-63B-4 (longitud mínima, lista de bloqueo, sin reglas de
//! composición, se aceptan espacios y Unicode).

use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use std::sync::{Arc, OnceLock};
use tokio::sync::Semaphore;

use crate::AuthError;

/// Con MFA obligatorio NIST permite 8; aquí se pide 12 como margen.
pub const MIN_CHARS: usize = 12;
pub const MAX_CHARS: usize = 128;
/// Hashes simultáneos: cada uno reserva 19 MiB. Evita agotar memoria con
/// una ráfaga de intentos.
const MAX_CONCURRENT: usize = 4;

/// Contraseñas comunes y obvias en el contexto de MH (lista corta; NIST
/// recomienda una lista de filtraciones más amplia, ver README).
const BLOCKLIST: &[&str] = &[
    "123456789012",
    "1234567890123",
    "12345678901234",
    "123456123456",
    "qwertyuiopas",
    "qwerty123456",
    "contraseña123",
    "contrasena123",
    "password1234",
    "password12345",
    "passwordpassword",
    "administrador",
    "administrator",
    "iloveyou1234",
    "abcdefghijkl",
    "111111111111",
    "000000000000",
    "aaaaaaaaaaaa",
    "mhsoluciones",
    "mhsoluciones1",
    "mhsoluciones123",
    "mhsolucionesempresariales",
    "mhnexus12345",
    "mhnexus2026",
    "monterrey2026",
    "nuevoleon2026",
    "bienvenido123",
    "bienvenida123",
    "cambiame1234",
    "temporal1234",
    "mexico123456",
    "123456qwerty",
    "1q2w3e4r5t6y",
    "zaq12wsxcde3",
];

fn argon() -> Argon2<'static> {
    #[allow(clippy::expect_used)]
    let params = Params::new(19 * 1024, 2, 1, None).expect("parámetros Argon2 válidos");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

fn gate() -> Arc<Semaphore> {
    static G: OnceLock<Arc<Semaphore>> = OnceLock::new();
    G.get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT)))
        .clone()
}

/// Política de contraseña. `email` y `name` evitan contraseñas derivadas
/// de la propia cuenta.
pub fn check_policy(pw: &str, email: &str, name: &str) -> Result<(), AuthError> {
    let n = pw.chars().count();
    if n < MIN_CHARS {
        return Err(AuthError::WeakPassword("muy_corta"));
    }
    if n > MAX_CHARS {
        return Err(AuthError::WeakPassword("muy_larga"));
    }
    let lower = pw.to_lowercase();
    let compact: String = lower.chars().filter(|c| c.is_alphanumeric()).collect();
    if BLOCKLIST.iter().any(|b| *b == lower || *b == compact) {
        return Err(AuthError::WeakPassword("demasiado_comun"));
    }
    let mut chars = lower.chars();
    if let Some(first) = chars.next() {
        if chars.all(|c| c == first) {
            return Err(AuthError::WeakPassword("demasiado_comun"));
        }
    }
    let local = email.split('@').next().unwrap_or("").to_lowercase();
    if local.len() >= 4 && compact.contains(&local.replace(['.', '_', '-'], "")) {
        return Err(AuthError::WeakPassword("contiene_tu_correo"));
    }
    for part in name.to_lowercase().split_whitespace() {
        if part.chars().count() >= 4 && lower.contains(part) {
            return Err(AuthError::WeakPassword("contiene_tu_nombre"));
        }
    }
    Ok(())
}

pub async fn hash(pw: String) -> Result<String, AuthError> {
    let _permit = gate()
        .acquire_owned()
        .await
        .map_err(|e| AuthError::Internal(e.to_string()))?;
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        argon()
            .hash_password(pw.as_bytes(), &salt)
            .map(|h| h.to_string())
            .map_err(|e| AuthError::Internal(e.to_string()))
    })
    .await
    .map_err(|e| AuthError::Internal(e.to_string()))?
}

/// Verifica contra un hash PHC. Con `None` verifica contra un hash ficticio
/// para que un correo inexistente tarde lo mismo que uno real.
pub async fn verify(pw: String, phc: Option<String>) -> Result<bool, AuthError> {
    let phc = match phc {
        Some(p) => p,
        None => dummy_hash().await?,
    };
    let _permit = gate()
        .acquire_owned()
        .await
        .map_err(|e| AuthError::Internal(e.to_string()))?;
    tokio::task::spawn_blocking(move || {
        let Ok(parsed) = PasswordHash::new(&phc) else {
            return false;
        };
        argon().verify_password(pw.as_bytes(), &parsed).is_ok()
    })
    .await
    .map_err(|e| AuthError::Internal(e.to_string()))
}

async fn dummy_hash() -> Result<String, AuthError> {
    static D: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();
    D.get_or_try_init(|| hash(crate::tokens::temporary_password()))
        .await
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy() {
        let ok = |p: &str| check_policy(p, "ana.lopez@mh.test", "Ana López");
        assert!(ok("caballo correcto batería grapa").is_ok());
        assert!(
            ok("x7#k2!m9q4@z").is_ok(),
            "12 caracteres sin reglas de composición"
        );
        assert!(matches!(
            ok("corta"),
            Err(AuthError::WeakPassword("muy_corta"))
        ));
        assert!(matches!(
            ok(&"a".repeat(129)),
            Err(AuthError::WeakPassword("muy_larga"))
        ));
        assert!(matches!(
            ok("MHSoluciones123"),
            Err(AuthError::WeakPassword("demasiado_comun"))
        ));
        assert!(matches!(
            ok("zzzzzzzzzzzzzz"),
            Err(AuthError::WeakPassword("demasiado_comun"))
        ));
        assert!(matches!(
            ok("analopez-2026!!"),
            Err(AuthError::WeakPassword("contiene_tu_correo"))
        ));
        assert!(matches!(
            ok("soy lópez y ya"),
            Err(AuthError::WeakPassword("contiene_tu_nombre"))
        ));
        // Cuenta caracteres, no bytes: 12 letras con acento pasan.
        assert!(ok("ñandúñandúñá").is_ok());
    }
}
