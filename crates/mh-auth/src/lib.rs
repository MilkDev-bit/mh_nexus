//! Inicio de sesión de MH Nexus: contraseña Argon2id + segundo factor TOTP
//! obligatorio, códigos de recuperación, bloqueo por intentos y alta de
//! usuarios por el administrador de la razón social activa.
//!
//! Las credenciales viven en tablas que el rol de aplicación no puede leer
//! (ver `008_auth.sql`); este crate solo llama funciones SECURITY DEFINER.

pub mod bootstrap;
pub mod crypto;
pub mod error;
pub mod flow;
pub mod password;
pub mod tokens;
pub mod totp;
pub mod users;

pub use crypto::AuthKey;
pub use error::AuthError;
pub use flow::{FinishInput, LoginStep, SessionIssued, Stage};

/// Duración de una sesión emitida por el inicio de sesión real.
pub const SESSION_TTL_HOURS: i64 = 12;
/// Nombre que verá la persona en su app de autenticación.
pub const TOTP_ISSUER: &str = "MH Nexus";
