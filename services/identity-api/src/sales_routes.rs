//! Rutas HTTP de Ventas, catálogo, obras y Explosión de Insumos.
//! Toda ruta exige `CompanyContext`; los permisos viven en `mh_sales`.

use crate::context::CompanyContext;
use crate::error::ApiError;
use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::Json;
use mh_sales::catalog::{self, NewParty, NewProduct, Party, Product};
use mh_sales::orders::{self, Action, NewLine, NewQuotation, Order, OrderSummary};
use mh_sales::projects::{self, BudgetLinePatch, Explosion, NewBudgetLine, NewProject};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

type Res<T> = Result<T, ApiError>;

#[derive(Deserialize)]
pub struct PartyQuery {
    kind: Option<String>,
}

pub async fn list_parties(
    mut ctx: CompanyContext,
    Query(q): Query<PartyQuery>,
) -> Res<Json<Vec<Party>>> {
    let customers = q.kind.as_deref() != Some("supplier");
    let rows = catalog::list_parties(&mut ctx.tx, customers).await?;
    ctx.tx.commit().await?;
    Ok(Json(rows))
}

pub async fn create_party(
    mut ctx: CompanyContext,
    Json(b): Json<NewParty>,
) -> Res<(StatusCode, Json<Party>)> {
    let p = catalog::create_party(&mut ctx.tx, &ctx.membership, b).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(p)))
}

pub async fn list_products(mut ctx: CompanyContext) -> Res<Json<Vec<Product>>> {
    let rows = catalog::list_products(&mut ctx.tx).await?;
    ctx.tx.commit().await?;
    Ok(Json(rows))
}

pub async fn create_product(
    mut ctx: CompanyContext,
    Json(b): Json<NewProduct>,
) -> Res<(StatusCode, Json<Product>)> {
    let p = catalog::create_product(&mut ctx.tx, &ctx.membership, b).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(p)))
}

#[derive(Deserialize)]
pub struct OrderQuery {
    status: Option<String>,
}

pub async fn list_orders(
    mut ctx: CompanyContext,
    Query(q): Query<OrderQuery>,
) -> Res<Json<Vec<OrderSummary>>> {
    let rows = orders::list_orders(&mut ctx.tx, &ctx.membership, q.status.as_deref()).await?;
    ctx.tx.commit().await?;
    Ok(Json(rows))
}

pub async fn create_order(
    mut ctx: CompanyContext,
    Json(b): Json<NewQuotation>,
) -> Res<(StatusCode, Json<Order>)> {
    let o = orders::create_quotation(&mut ctx.tx, &ctx.membership, b).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(o)))
}

pub async fn get_order(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<Order>> {
    let o = orders::get_order(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(o))
}

pub async fn add_order_line(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<NewLine>,
) -> Res<Json<Order>> {
    let o = orders::add_line(&mut ctx.tx, &ctx.membership, id, b).await?;
    ctx.tx.commit().await?;
    Ok(Json(o))
}

pub async fn delete_order_line(
    mut ctx: CompanyContext,
    Path((id, line)): Path<(Uuid, Uuid)>,
) -> Res<Json<Order>> {
    let o = orders::delete_line(&mut ctx.tx, &ctx.membership, id, line).await?;
    ctx.tx.commit().await?;
    Ok(Json(o))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionBody {
    action: Action,
    row_version: i64,
}

pub async fn order_action(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<ActionBody>,
) -> Res<Json<Order>> {
    let o = orders::transition(&mut ctx.tx, &ctx.membership, id, b.action, b.row_version).await?;
    ctx.tx.commit().await?;
    Ok(Json(o))
}

pub async fn create_project(
    mut ctx: CompanyContext,
    Json(b): Json<NewProject>,
) -> Res<(StatusCode, Json<Value>)> {
    let id = projects::create_project(&mut ctx.tx, &ctx.membership, b).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageBody {
    stage: String,
    row_version: i64,
}

pub async fn move_stage(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<StageBody>,
) -> Res<Json<Value>> {
    let v = projects::move_stage(&mut ctx.tx, &ctx.membership, id, &b.stage, b.row_version).await?;
    ctx.tx.commit().await?;
    Ok(Json(json!({ "row_version": v })))
}

pub async fn explosion(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<Explosion>> {
    let e = projects::explosion(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(e))
}

pub async fn add_budget_line(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<NewBudgetLine>,
) -> Res<(StatusCode, Json<Value>)> {
    let line = projects::add_budget_line(&mut ctx.tx, &ctx.membership, id, b).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": line }))))
}

pub async fn update_budget_line(
    mut ctx: CompanyContext,
    Path((id, line)): Path<(Uuid, Uuid)>,
    Json(b): Json<BudgetLinePatch>,
) -> Res<Json<Value>> {
    let v = projects::update_budget_line(&mut ctx.tx, &ctx.membership, id, line, b).await?;
    ctx.tx.commit().await?;
    Ok(Json(json!({ "row_version": v })))
}

#[derive(Deserialize)]
pub struct VersionQuery {
    row_version: i64,
}

pub async fn delete_budget_line(
    mut ctx: CompanyContext,
    Path((id, line)): Path<(Uuid, Uuid)>,
    Query(q): Query<VersionQuery>,
) -> Res<StatusCode> {
    projects::delete_budget_line(&mut ctx.tx, &ctx.membership, id, line, q.row_version).await?;
    ctx.tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
