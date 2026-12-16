//! Rutas de conectores: webhook firmado (sin sesión de usuario) y
//! administración de llaves y bandejas (solo admin de la empresa activa).

use crate::context::CompanyContext;
use crate::error::ApiError;
use crate::AppState;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use mh_connectors::{
    self as cx, ConnectorKey, InboxEvent, IssuedKey, OutboxEvent, Receipt, SignedRequest,
};
use serde::Deserialize;
use uuid::Uuid;

type Res<T> = Result<T, ApiError>;

fn header<'a>(h: &'a HeaderMap, name: &str) -> &'a str {
    h.get(name).and_then(|v| v.to_str().ok()).unwrap_or("")
}

/// `POST /api/v1/webhooks/inbound`
///
/// Cabeceras: `X-MH-Key-Id`, `X-MH-Timestamp` (segundos Unix) y
/// `X-MH-Signature: v1=<hex(HMAC-SHA256(secreto, "<ts>.<cuerpo>"))>`.
/// Cuerpo: `{"event_id", "event_type", "occurred_at"?, "data"}`.
pub async fn inbound(
    State(st): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Res<(StatusCode, Json<Receipt>)> {
    if !header(&headers, "content-type").starts_with("application/json") {
        return Err(ApiError::BadRequest("se_espera_application_json"));
    }
    let r = cx::receive(
        &st.pool,
        st.connector_key.as_deref(),
        SignedRequest {
            key_id: header(&headers, "x-mh-key-id"),
            timestamp: header(&headers, "x-mh-timestamp"),
            signature: header(&headers, "x-mh-signature"),
            body: &body,
        },
        chrono::Utc::now().timestamp(),
    )
    .await?;
    let code = if r.status.starts_with("duplicate") {
        StatusCode::OK
    } else {
        StatusCode::ACCEPTED
    };
    Ok((code, Json(r)))
}

pub async fn list_keys(mut ctx: CompanyContext) -> Res<Json<Vec<ConnectorKey>>> {
    let r = cx::list_keys(&mut ctx.tx, &ctx.membership).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewKey {
    source_system: String,
}

pub async fn create_key(
    State(st): State<AppState>,
    mut ctx: CompanyContext,
    Json(b): Json<NewKey>,
) -> Res<(StatusCode, Json<IssuedKey>)> {
    let r = cx::create_key(
        &mut ctx.tx,
        &ctx.membership,
        st.connector_key.as_deref(),
        ctx.company,
        &b.source_system,
    )
    .await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(r)))
}

pub async fn revoke_key(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<ConnectorKey>> {
    let r = cx::revoke_key(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
pub struct InboxQuery {
    status: Option<String>,
}

pub async fn inbox(
    mut ctx: CompanyContext,
    Query(q): Query<InboxQuery>,
) -> Res<Json<Vec<InboxEvent>>> {
    let r = cx::list_inbox(&mut ctx.tx, &ctx.membership, q.status.as_deref()).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn retry(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<Receipt>> {
    let r = cx::retry(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn outbox(mut ctx: CompanyContext) -> Res<Json<Vec<OutboxEvent>>> {
    let r = cx::list_outbox(&mut ctx.tx, &ctx.membership).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}
