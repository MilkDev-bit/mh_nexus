#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    /// Correo o contraseña incorrectos, cuenta inactiva o bloqueada. Siempre
    /// la misma respuesta para no revelar qué cuentas existen.
    #[error("credenciales inválidas")]
    InvalidCredentials,
    /// Reto inexistente, vencido, agotado o en otra etapa.
    #[error("reto inválido o vencido")]
    ChallengeInvalid,
    /// Código TOTP o de recuperación incorrecto (o ya usado).
    #[error("código inválido")]
    CodeInvalid,
    /// La contraseña nueva no cumple la política.
    #[error("contraseña débil: {0}")]
    WeakPassword(&'static str),
    #[error("sin permiso")]
    Forbidden,
    #[error("no encontrado")]
    NotFound,
    #[error("conflicto: {0}")]
    Conflict(String),
    #[error("inválido: {0}")]
    Invalid(String),
    /// Falta `MH_AUTH_MASTER_KEY`: no se puede cifrar ni leer el secreto TOTP.
    #[error("servicio no configurado")]
    Unavailable,
    #[error("error interno: {0}")]
    Internal(String),
    #[error(transparent)]
    Db(sqlx::Error),
}

impl From<sqlx::Error> for AuthError {
    fn from(e: sqlx::Error) -> Self {
        let Some(db) = e.as_database_error() else {
            return Self::Db(e);
        };
        let msg = db.message().to_string();
        match db.code().as_deref() {
            Some("MH409") => Self::Conflict(msg),
            Some("MH422") => Self::Invalid(msg),
            Some("23514") | Some("23502") => Self::Invalid("regla_de_validacion".into()),
            Some("23505") => Self::Conflict("duplicado".into()),
            Some("42501") => Self::Forbidden,
            _ => Self::Db(e),
        }
    }
}

impl From<mh_db::DbError> for AuthError {
    fn from(e: mh_db::DbError) -> Self {
        Self::Internal(e.to_string())
    }
}
