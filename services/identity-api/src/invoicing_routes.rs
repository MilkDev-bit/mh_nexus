//! Facturación CFDI 4.0 de ingresos y cobranza (REP).
//!
//! Timbrar y cancelar usan el PAC configurado en `MH_PAC_MODE`; sin él
//! responden 503. Hoy solo existe el modo `simulado` (sin validez fiscal).

use crate::context::CompanyContext;
use crate::error::ApiError;
use crate::AppState;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use mh_invoicing::catalogs::{self, Catalogs};
use mh_invoicing::invoices::{
    self as inv, CancelInvoice, InvoiceDetail, InvoiceSummary, Invoiceable, ListFilter, NewInvoice,
};
use mh_invoicing::payments::{self as pay, CancelPayment, NewPayment, Payment, PaymentList};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

type Res<T> = Result<T, ApiError>;

#[derive(Serialize)]
pub struct CatalogsResponse {
    #[serde(flatten)]
    catalogs: Catalogs,
    /// `simulado`, o `null` si no hay PAC configurado.
    pac_mode: Option<&'static str>,
}

/// Catálogos SAT y modo del PAC (cualquier miembro de la razón social).
pub async fn catalogs(
    State(st): State<AppState>,
    ctx: CompanyContext,
) -> Res<Json<CatalogsResponse>> {
    drop(ctx);
    Ok(Json(CatalogsResponse {
        catalogs: catalogs::catalogs(),
        pac_mode: st.pac.as_ref().map(|p| p.mode()),
    }))
}

pub async fn list(
    mut ctx: CompanyContext,
    Query(f): Query<ListFilter>,
) -> Res<Json<Vec<InvoiceSummary>>> {
    let r = inv::list(&mut ctx.tx, &ctx.membership, &f).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn get(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<InvoiceDetail>> {
    let r = inv::get(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn invoiceable(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<Invoiceable>> {
    let r = inv::invoiceable(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn create(
    mut ctx: CompanyContext,
    Path(order): Path<Uuid>,
    Json(b): Json<NewInvoice>,
) -> Res<(StatusCode, Json<InvoiceDetail>)> {
    let r = inv::create(&mut ctx.tx, &ctx.membership, order, b).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(r)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Version {
    row_version: i64,
}

pub async fn stamp(
    State(st): State<AppState>,
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<Version>,
) -> Res<Json<InvoiceDetail>> {
    let r = inv::stamp(
        &mut ctx.tx,
        &ctx.membership,
        st.pac.as_ref(),
        id,
        b.row_version,
    )
    .await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn discard(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<Version>,
) -> Res<Json<InvoiceDetail>> {
    let r = inv::discard(&mut ctx.tx, &ctx.membership, id, b.row_version).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn cancel(
    State(st): State<AppState>,
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<CancelInvoice>,
) -> Res<Json<InvoiceDetail>> {
    let r = inv::cancel(&mut ctx.tx, &ctx.membership, st.pac.as_ref(), id, b).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

fn xml_response(name: String, xml: String) -> Response {
    let mut res = xml.into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/xml; charset=utf-8"),
    );
    // El nombre sale de serie/folio/RFC (caracteres seguros), pero se filtra igual.
    let safe: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .collect();
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{safe}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    res
}

pub async fn xml(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Response> {
    let (name, x) = inv::xml(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(xml_response(name, x))
}

pub async fn list_payments(mut ctx: CompanyContext) -> Res<Json<PaymentList>> {
    let r = pay::list(&mut ctx.tx, &ctx.membership).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn get_payment(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<Payment>> {
    let r = pay::get(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn create_payment(
    mut ctx: CompanyContext,
    Json(b): Json<NewPayment>,
) -> Res<(StatusCode, Json<Payment>)> {
    let r = pay::create(&mut ctx.tx, &ctx.membership, b).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(r)))
}

pub async fn stamp_rep(
    State(st): State<AppState>,
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<Version>,
) -> Res<Json<Payment>> {
    let r = pay::stamp_rep(
        &mut ctx.tx,
        &ctx.membership,
        st.pac.as_ref(),
        id,
        b.row_version,
    )
    .await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn cancel_payment(
    State(st): State<AppState>,
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<CancelPayment>,
) -> Res<Json<Payment>> {
    let r = pay::cancel(&mut ctx.tx, &ctx.membership, st.pac.as_ref(), id, b).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn rep_xml(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Response> {
    let (name, x) = pay::rep_xml(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(xml_response(name, x))
}
