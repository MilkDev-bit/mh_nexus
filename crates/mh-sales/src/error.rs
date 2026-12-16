#[derive(Debug, thiserror::Error)]
pub enum SalesError {
    #[error("sin permiso")]
    Forbidden,
    #[error("no encontrado")]
    NotFound,
    /// Estado o versión no permiten la operación (HTTP 409).
    #[error("conflicto: {0}")]
    Conflict(String),
    /// Datos inválidos o regla de negocio incumplida (HTTP 422).
    #[error("inválido: {0}")]
    Invalid(String),
    /// Servicio externo sin configurar (p. ej. PAC de timbrado) (HTTP 503).
    #[error("servicio no configurado")]
    Unavailable,
    #[error(transparent)]
    Db(sqlx::Error),
}

impl From<sqlx::Error> for SalesError {
    fn from(e: sqlx::Error) -> Self {
        let Some(db) = e.as_database_error() else {
            return Self::Db(e);
        };
        let msg = db.message().to_string();
        match db.code().as_deref() {
            Some("MH409") => Self::Conflict(msg),
            Some("MH422") => Self::Invalid(msg),
            Some("23514") | Some("23502") => Self::Invalid("regla_de_validacion".into()),
            // FK compuesta: referencia inexistente o de otra razón social.
            Some("23503") => Self::Invalid("referencia_invalida".into()),
            Some("23505") => Self::Conflict("duplicado".into()),
            Some("22P02") | Some("22003") => Self::Invalid("valor_invalido".into()),
            Some("42501") => Self::Forbidden,
            _ => Self::Db(e),
        }
    }
}
