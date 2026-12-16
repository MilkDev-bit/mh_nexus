#[derive(Debug, thiserror::Error)]
pub enum RagError {
    #[error("sin permiso")]
    Forbidden,
    #[error("no encontrado")]
    NotFound,
    #[error("conflicto: {0}")]
    Conflict(String),
    #[error("inválido: {0}")]
    Invalid(String),
    #[error("demasiadas consultas")]
    RateLimited,
    #[error("servicio no configurado")]
    Unavailable,
    #[error("proveedor externo: {0}")]
    Upstream(String),
    #[error(transparent)]
    Db(#[from] mh_db::DbError),
}

impl From<sqlx::Error> for RagError {
    fn from(e: sqlx::Error) -> Self {
        if let sqlx::Error::Database(d) = &e {
            match d.code().as_deref() {
                Some("MH409") | Some("23505") => return Self::Conflict(d.message().to_owned()),
                Some("MH422") | Some("23514") | Some("23503") => {
                    return Self::Invalid(d.message().to_owned())
                }
                Some("42501") => return Self::Forbidden,
                _ => {}
            }
        }
        Self::Db(mh_db::DbError::Sqlx(e))
    }
}
