use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// Errores de la API. Los mensajes no revelan si una empresa existe:
/// "no existe" y "no eres miembro" responden igual (403).
#[derive(Debug)]
pub enum ApiError {
    Unauthorized,
    Forbidden,
    BadRequest(&'static str),
    NotFound,
    Conflict(String),
    Unprocessable(String),
    /// Límite de consultas excedido.
    TooManyRequests,
    /// Falló un proveedor externo (modelo, embeddings, broker).
    BadGateway,
    /// Servicio sin configurar (p. ej. falta la llave maestra de conectores).
    Unavailable,
    Internal,
    /// Errores del inicio de sesión con su propio código.
    Auth(StatusCode, &'static str, Option<String>),
}

impl From<mh_auth::AuthError> for ApiError {
    fn from(e: mh_auth::AuthError) -> Self {
        use mh_auth::AuthError as E;
        match e {
            E::InvalidCredentials => {
                Self::Auth(StatusCode::UNAUTHORIZED, "credenciales_invalidas", None)
            }
            E::ChallengeInvalid => Self::Auth(StatusCode::UNAUTHORIZED, "reto_invalido", None),
            E::CodeInvalid => Self::Auth(StatusCode::UNAUTHORIZED, "codigo_invalido", None),
            E::WeakPassword(c) => Self::Auth(
                StatusCode::UNPROCESSABLE_ENTITY,
                "contrasena_debil",
                Some(c.into()),
            ),
            E::Forbidden => Self::Forbidden,
            E::NotFound => Self::NotFound,
            E::Conflict(m) => Self::Conflict(m),
            E::Invalid(m) => Self::Unprocessable(m),
            E::Unavailable => Self::Unavailable,
            E::Internal(m) => {
                tracing::error!(error = %m, "error interno de autenticación");
                Self::Internal
            }
            E::Db(e) => e.into(),
        }
    }
}

impl From<mh_connectors::ConnectorError> for ApiError {
    fn from(e: mh_connectors::ConnectorError) -> Self {
        use mh_connectors::ConnectorError as E;
        match e {
            E::Unauthenticated => Self::Unauthorized,
            E::Forbidden => Self::Forbidden,
            E::NotFound => Self::NotFound,
            E::Conflict(m) => Self::Conflict(m),
            E::Invalid(m) => Self::Unprocessable(m),
            E::Unavailable => Self::Unavailable,
            E::Db(e) => e.into(),
        }
    }
}

impl From<mh_sales::SalesError> for ApiError {
    fn from(e: mh_sales::SalesError) -> Self {
        use mh_sales::SalesError as E;
        match e {
            E::Forbidden => Self::Forbidden,
            E::NotFound => Self::NotFound,
            E::Conflict(m) => Self::Conflict(m),
            E::Invalid(m) => Self::Unprocessable(m),
            E::Unavailable => Self::Unavailable,
            E::Db(e) => e.into(),
        }
    }
}

impl From<mh_rag::RagError> for ApiError {
    fn from(e: mh_rag::RagError) -> Self {
        use mh_rag::RagError as E;
        match e {
            E::Forbidden => Self::Forbidden,
            E::NotFound => Self::NotFound,
            E::Conflict(m) => Self::Conflict(m),
            E::Invalid(m) => Self::Unprocessable(m),
            E::RateLimited => Self::TooManyRequests,
            E::Unavailable => Self::Unavailable,
            E::Upstream(m) => {
                tracing::error!(error = %m, "proveedor externo falló");
                Self::BadGateway
            }
            E::Db(e) => e.into(),
        }
    }
}

impl From<mh_messaging::MessagingError> for ApiError {
    fn from(e: mh_messaging::MessagingError) -> Self {
        use mh_messaging::MessagingError as E;
        match e {
            E::Forbidden => Self::Forbidden,
            E::NotFound => Self::NotFound,
            E::Conflict(m) => Self::Conflict(m),
            E::Invalid(m) => Self::Unprocessable(m),
            E::Db(e) => e.into(),
        }
    }
}

impl From<mh_db::DbError> for ApiError {
    fn from(e: mh_db::DbError) -> Self {
        tracing::error!(error = %e, "error de base de datos");
        Self::Internal
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        tracing::error!(error = %e, "error de base de datos");
        Self::Internal
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, detail) = match self {
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "no_autenticado", None),
            Self::Forbidden => (StatusCode::FORBIDDEN, "sin_permiso", None),
            Self::BadRequest(c) => (StatusCode::BAD_REQUEST, c, None),
            // 404 también para recursos de otra razón social (no se distinguen).
            Self::NotFound => (StatusCode::NOT_FOUND, "no_encontrado", None),
            Self::Conflict(d) => (StatusCode::CONFLICT, "conflicto", Some(d)),
            Self::Unprocessable(d) => (StatusCode::UNPROCESSABLE_ENTITY, "invalido", Some(d)),
            Self::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "no_configurado", None),
            Self::TooManyRequests => (StatusCode::TOO_MANY_REQUESTS, "demasiadas_consultas", None),
            Self::BadGateway => (StatusCode::BAD_GATEWAY, "proveedor_externo", None),
            Self::Internal => (StatusCode::INTERNAL_SERVER_ERROR, "error_interno", None),
            Self::Auth(st, c, d) => (st, c, d),
        };
        (status, Json(json!({ "error": code, "detalle": detail }))).into_response()
    }
}
