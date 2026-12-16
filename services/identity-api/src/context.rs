//! Extractores `Authenticated` y `CompanyContext`.

use crate::error::ApiError;
use crate::AppState;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use mh_core::{CompanyId, UserId};
use mh_db::{begin_company_tx, load_membership, resolve_session, Membership, Tx};
use sha2::{Digest, Sha256};

/// Longitud mínima de un token opaco (≥ 128 bits en base64/hex).
const MIN_TOKEN_LEN: usize = 32;

/// Usuario autenticado, sin empresa activa.
pub struct Authenticated {
    pub user: UserId,
}

/// Contexto obligatorio para cualquier operación de negocio. Contiene una
/// transacción con `app.current_company_id` fijado: toda consulta hecha con
/// `ctx.tx` queda limitada por RLS a la razón social activa.
pub struct CompanyContext {
    pub user: UserId,
    pub company: CompanyId,
    pub membership: Membership,
    pub tx: Tx,
}

pub(crate) fn bearer(parts: &Parts) -> Result<&str, ApiError> {
    parts
        .headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|t| t.len() >= MIN_TOKEN_LEN)
        .ok_or(ApiError::Unauthorized)
}

async fn authenticate(parts: &Parts, state: &AppState) -> Result<UserId, ApiError> {
    let token = bearer(parts)?;
    let hash = Sha256::digest(token.as_bytes());
    resolve_session(&state.pool, &hash)
        .await?
        .ok_or(ApiError::Unauthorized)
}

impl FromRequestParts<AppState> for Authenticated {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        Ok(Self {
            user: authenticate(parts, state).await?,
        })
    }
}

impl FromRequestParts<AppState> for CompanyContext {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let user = authenticate(parts, state).await?;
        let company: CompanyId = parts
            .headers
            .get("x-company-id")
            .and_then(|v| v.to_str().ok())
            .ok_or(ApiError::BadRequest("falta_x_company_id"))?
            .parse()
            .map_err(|_| ApiError::BadRequest("x_company_id_invalido"))?;
        let mut tx = begin_company_tx(&state.pool, company, user).await?;
        let membership = load_membership(&mut tx, user)
            .await?
            .ok_or(ApiError::Forbidden)?;
        Ok(Self {
            user,
            company,
            membership,
            tx,
        })
    }
}
