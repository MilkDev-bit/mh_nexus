//! Nómina (CFDI de nómina de CONTPAQi). RH importa y ve recibos;
//! Contabilidad ve totales y genera la póliza.

use crate::context::CompanyContext;
use crate::error::ApiError;
use axum::body::Bytes;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use mh_payroll::{
    CancelReceipt, ControlNet, EntryAccounts, ImportResult, ImportStatus, Receipt, ReceiptLine, Run,
};
use uuid::Uuid;

type Res<T> = Result<T, ApiError>;

/// Cuerpo: un XML de CFDI de nómina tal cual (`application/xml` o `text/xml`).
pub async fn import(
    mut ctx: CompanyContext,
    headers: HeaderMap,
    body: Bytes,
) -> Res<(StatusCode, Json<ImportResult>)> {
    let ct = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !(ct.starts_with("application/xml") || ct.starts_with("text/xml")) {
        return Err(ApiError::BadRequest("se_espera_xml"));
    }
    let r = mh_payroll::import_xml(&mut ctx.tx, ctx.company, &ctx.membership, &body).await?;
    ctx.tx.commit().await?;
    let code = if r.status == ImportStatus::Imported {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((code, Json(r)))
}

pub async fn runs(mut ctx: CompanyContext) -> Res<Json<Vec<Run>>> {
    let r = mh_payroll::list_runs(&mut ctx.tx, &ctx.membership).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn run(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<Run>> {
    let r = mh_payroll::get_run(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn receipts(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<Vec<Receipt>>> {
    let r = mh_payroll::receipts(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn receipt_lines(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
) -> Res<Json<Vec<ReceiptLine>>> {
    let r = mh_payroll::receipt_lines(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn cancel_receipt(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<CancelReceipt>,
) -> Res<StatusCode> {
    mh_payroll::cancel_receipt(&mut ctx.tx, &ctx.membership, id, b).await?;
    ctx.tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn control_net(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<ControlNet>,
) -> Res<Json<Run>> {
    let r = mh_payroll::set_control_net(&mut ctx.tx, &ctx.membership, id, b).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn entry(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<EntryAccounts>,
) -> Res<Json<Run>> {
    let r = mh_payroll::generate_entry(&mut ctx.tx, ctx.company, &ctx.membership, id, b).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn allocations(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
) -> Res<Json<Vec<mh_payroll::Allocation>>> {
    let r = mh_payroll::allocations(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn set_allocations(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<mh_payroll::SetAllocations>,
) -> Res<Json<Vec<mh_payroll::Allocation>>> {
    let r = mh_payroll::set_allocations(&mut ctx.tx, ctx.company, &ctx.membership, id, b).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn run_allocations(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
) -> Res<Json<mh_payroll::RunAllocationSummary>> {
    let r = mh_payroll::run_allocations(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn allocate_run(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<mh_payroll::AllocateRun>,
) -> Res<Json<mh_payroll::RunAllocationSummary>> {
    let r = mh_payroll::allocate_run(&mut ctx.tx, ctx.company, &ctx.membership, id, b).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}
