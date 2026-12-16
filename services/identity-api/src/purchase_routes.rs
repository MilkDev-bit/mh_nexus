//! Rutas HTTP de Compras y ejecución de la Explosión de Insumos.

use crate::context::CompanyContext;
use crate::error::ApiError;
use axum::body::Bytes;
use axum::extract::{Path, Query};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use mh_sales::purchases::{
    self, Execution, FromShortages, NewPurchaseOrder, NewStockMovement, PoAction, PoSummary,
    PurchaseOrder, ReceiveLine, SupplierInvoice,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

type Res<T> = Result<T, ApiError>;

#[derive(Deserialize)]
pub struct PoQuery {
    project_id: Option<Uuid>,
}

pub async fn list(mut ctx: CompanyContext, Query(q): Query<PoQuery>) -> Res<Json<Vec<PoSummary>>> {
    let r = purchases::list_purchase_orders(&mut ctx.tx, &ctx.membership, q.project_id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn create(
    mut ctx: CompanyContext,
    Json(b): Json<NewPurchaseOrder>,
) -> Res<(StatusCode, Json<PurchaseOrder>)> {
    let r = purchases::create_purchase_order(&mut ctx.tx, &ctx.membership, b).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(r)))
}

pub async fn get(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<PurchaseOrder>> {
    let r = purchases::get_purchase_order(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionBody {
    action: PoAction,
    row_version: i64,
}

pub async fn action(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<ActionBody>,
) -> Res<Json<PurchaseOrder>> {
    let r = purchases::po_action(&mut ctx.tx, &ctx.membership, id, b.action, b.row_version).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiveBody {
    lines: Vec<ReceiveLine>,
}

pub async fn receive(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<ReceiveBody>,
) -> Res<Json<PurchaseOrder>> {
    let r = purchases::receive(&mut ctx.tx, &ctx.membership, id, b.lines).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

/// Cuerpo = XML crudo (`Content-Type: application/xml`).
pub async fn upload_invoice(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    body: Bytes,
) -> Res<(StatusCode, Json<SupplierInvoice>)> {
    let ct = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !(ct.starts_with("application/xml") || ct.starts_with("text/xml")) {
        return Err(ApiError::BadRequest("se_espera_application_xml"));
    }
    let r = purchases::upload_supplier_invoice(&mut ctx.tx, &ctx.membership, id, &body).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(r)))
}

pub async fn requisition(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<FromShortages>,
) -> Res<(StatusCode, Json<PurchaseOrder>)> {
    let r = purchases::requisition_from_shortages(&mut ctx.tx, &ctx.membership, id, b).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(r)))
}

pub async fn execution(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<Execution>> {
    let r = purchases::execution(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn stock_movement(
    mut ctx: CompanyContext,
    Json(b): Json<NewStockMovement>,
) -> Res<(StatusCode, Json<Value>)> {
    let id = purchases::register_stock_movement(&mut ctx.tx, &ctx.membership, b).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}
