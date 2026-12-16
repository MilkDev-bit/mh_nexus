//! Rentabilidad por Obra y gastos de obra.

use crate::context::CompanyContext;
use crate::error::ApiError;
use axum::extract::Path;
use axum::http::StatusCode;
use axum::Json;
use mh_sales::profitability::{self as pr, Expense, NewExpense, Profitability, ProjectDetail};
use serde::Deserialize;
use uuid::Uuid;

type Res<T> = Result<T, ApiError>;

pub async fn list(mut ctx: CompanyContext) -> Res<Json<Profitability>> {
    let r = pr::list(&mut ctx.tx, &ctx.membership).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn detail(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<ProjectDetail>> {
    let r = pr::detail(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn list_expenses(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
) -> Res<Json<Vec<Expense>>> {
    let r = pr::list_expenses(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn create_expense(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<NewExpense>,
) -> Res<(StatusCode, Json<Expense>)> {
    let r = pr::create_expense(&mut ctx.tx, &ctx.membership, id, b).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(r)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelBody {
    row_version: i64,
    reason: String,
}

pub async fn cancel_expense(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<CancelBody>,
) -> Res<Json<Expense>> {
    let r = pr::cancel_expense(&mut ctx.tx, &ctx.membership, id, b.row_version, &b.reason).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}
