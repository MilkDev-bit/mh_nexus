//! Migrador histórico de Odoo (solo admin; el histórico lo consultan
//! también Contabilidad y Facturación).

use crate::context::CompanyContext;
use crate::error::ApiError;
use axum::body::Bytes;
use axum::extract::{Path, Query};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use mh_odoo::{Batch, HistoricalInvoice, Record, RecordFilter, Relink, SetLink};
use serde::Deserialize;
use uuid::Uuid;

type Res<T> = Result<T, ApiError>;

/// Cuerpo: el paquete `mh-odoo-v1` tal cual (`application/json`).
pub async fn stage(
    mut ctx: CompanyContext,
    headers: HeaderMap,
    body: Bytes,
) -> Res<(StatusCode, Json<Batch>)> {
    let ct = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !ct.starts_with("application/json") {
        return Err(ApiError::BadRequest("se_espera_json"));
    }
    let r = mh_odoo::stage(&mut ctx.tx, ctx.company, &ctx.membership, &body).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(r)))
}

pub async fn batches(mut ctx: CompanyContext) -> Res<Json<Vec<Batch>>> {
    let r = mh_odoo::list_batches(&mut ctx.tx, &ctx.membership).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn batch(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<Batch>> {
    let r = mh_odoo::get_batch(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn records(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Query(f): Query<RecordFilter>,
) -> Res<Json<Vec<Record>>> {
    let r = mh_odoo::records(&mut ctx.tx, &ctx.membership, id, f).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn set_link(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<SetLink>,
) -> Res<StatusCode> {
    mh_odoo::set_link(&mut ctx.tx, &ctx.membership, id, b).await?;
    ctx.tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn commit(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<Batch>> {
    let r = mh_odoo::commit(&mut ctx.tx, ctx.company, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn discard(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<Batch>> {
    let r = mh_odoo::discard(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
pub struct HistoryQuery {
    pub project_id: Option<Uuid>,
}

pub async fn historical_invoices(
    mut ctx: CompanyContext,
    Query(q): Query<HistoryQuery>,
) -> Res<Json<Vec<HistoricalInvoice>>> {
    let r = mh_odoo::historical_invoices(&mut ctx.tx, &ctx.membership, q.project_id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn relink_invoice(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<Relink>,
) -> Res<StatusCode> {
    mh_odoo::relink_invoice(&mut ctx.tx, &ctx.membership, id, b).await?;
    ctx.tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
