//! Contabilidad y bancos (rol Contabilidad o admin).

use crate::context::CompanyContext;
use crate::error::ApiError;
use axum::body::Bytes;
use axum::extract::{Path, Query};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use chrono::{Datelike, NaiveDate, Utc};
use mh_accounting::banks::{
    self, BankAccount, Candidate, FromLine, ImportResult, NewBankAccount, StatementLine,
};
use mh_accounting::chart::{self, Account, AccountPatch, NewAccount};
use mh_accounting::entries::{self, Entry, EntryInput, EntrySummary};
use mh_accounting::periods::{self, Period};
use mh_accounting::reports::{self, TrialBalance};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

type Res<T> = Result<T, ApiError>;

// ---- Catálogo ----

pub async fn accounts(mut ctx: CompanyContext) -> Res<Json<Vec<Account>>> {
    let r = chart::list(&mut ctx.tx, &ctx.membership).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn create_account(
    mut ctx: CompanyContext,
    Json(b): Json<NewAccount>,
) -> Res<(StatusCode, Json<Account>)> {
    let r = chart::create(&mut ctx.tx, ctx.company, &ctx.membership, b).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(r)))
}

pub async fn load_base_chart(mut ctx: CompanyContext) -> Res<Json<Value>> {
    let n = chart::load_base(&mut ctx.tx, ctx.company, &ctx.membership).await?;
    ctx.tx.commit().await?;
    Ok(Json(json!({ "created": n })))
}

pub async fn update_account(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<AccountPatch>,
) -> Res<Json<Account>> {
    let r = chart::update(&mut ctx.tx, &ctx.membership, id, b).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

// ---- Periodos ----

pub async fn list_periods(mut ctx: CompanyContext) -> Res<Json<Vec<Period>>> {
    let r = periods::list(&mut ctx.tx, &ctx.membership).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn close_period(
    mut ctx: CompanyContext,
    Path((y, m)): Path<(i32, i32)>,
) -> Res<Json<Period>> {
    let r = periods::set_status(&mut ctx.tx, ctx.company, &ctx.membership, y, m, false).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn reopen_period(
    mut ctx: CompanyContext,
    Path((y, m)): Path<(i32, i32)>,
) -> Res<Json<Period>> {
    let r = periods::set_status(&mut ctx.tx, ctx.company, &ctx.membership, y, m, true).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

// ---- Pólizas ----

#[derive(Deserialize)]
pub struct PeriodQuery {
    year: Option<i32>,
    month: Option<i32>,
}

impl PeriodQuery {
    fn resolve(&self) -> (i32, i32) {
        let now = Utc::now().date_naive();
        (
            self.year.unwrap_or(now.year()),
            self.month
                .unwrap_or(i32::try_from(now.month()).unwrap_or(1)),
        )
    }
}

pub async fn list_entries(
    mut ctx: CompanyContext,
    Query(q): Query<PeriodQuery>,
) -> Res<Json<Vec<EntrySummary>>> {
    let (y, m) = q.resolve();
    let r = entries::list(&mut ctx.tx, &ctx.membership, y, m).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn create_entry(
    mut ctx: CompanyContext,
    Json(b): Json<EntryInput>,
) -> Res<(StatusCode, Json<Entry>)> {
    let r = entries::create(&mut ctx.tx, ctx.company, &ctx.membership, b).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(r)))
}

pub async fn get_entry(mut ctx: CompanyContext, Path(id): Path<Uuid>) -> Res<Json<Entry>> {
    let r = entries::get(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateEntryBody {
    row_version: i64,
    #[serde(flatten)]
    entry: EntryInput,
}

pub async fn update_entry(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<UpdateEntryBody>,
) -> Res<Json<Entry>> {
    let r = entries::update_draft(
        &mut ctx.tx,
        ctx.company,
        &ctx.membership,
        id,
        b.row_version,
        b.entry,
    )
    .await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionBody {
    row_version: i64,
}

pub async fn delete_entry(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<VersionBody>,
) -> Res<StatusCode> {
    entries::delete_draft(&mut ctx.tx, &ctx.membership, id, b.row_version).await?;
    ctx.tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn post_entry(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<VersionBody>,
) -> Res<Json<Entry>> {
    let r = entries::post(&mut ctx.tx, &ctx.membership, id, b.row_version).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReverseBody {
    entry_date: NaiveDate,
    reason: String,
}

pub async fn reverse_entry(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<ReverseBody>,
) -> Res<(StatusCode, Json<Entry>)> {
    let r = entries::reverse(
        &mut ctx.tx,
        ctx.company,
        &ctx.membership,
        ctx.user,
        id,
        b.entry_date,
        &b.reason,
    )
    .await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(r)))
}

pub async fn trial_balance(
    mut ctx: CompanyContext,
    Query(q): Query<PeriodQuery>,
) -> Res<Json<TrialBalance>> {
    let (y, m) = q.resolve();
    let r = reports::trial_balance(&mut ctx.tx, &ctx.membership, y, m).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

// ---- Bancos ----

pub async fn bank_accounts(mut ctx: CompanyContext) -> Res<Json<Vec<BankAccount>>> {
    let r = banks::list_accounts(&mut ctx.tx, &ctx.membership).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn create_bank_account(
    mut ctx: CompanyContext,
    Json(b): Json<NewBankAccount>,
) -> Res<(StatusCode, Json<BankAccount>)> {
    let r = banks::create_account(&mut ctx.tx, ctx.company, &ctx.membership, b).await?;
    ctx.tx.commit().await?;
    Ok((StatusCode::CREATED, Json(r)))
}

/// Cuerpo: el CSV tal cual (`text/csv`).
pub async fn import_statement(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    body: Bytes,
) -> Res<Json<ImportResult>> {
    let ct = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !(ct.starts_with("text/csv") || ct.starts_with("text/plain")) {
        return Err(ApiError::BadRequest("se_espera_text_csv"));
    }
    let text = std::str::from_utf8(&body)
        .map_err(|_| ApiError::Unprocessable("el archivo debe estar en UTF-8".into()))?;
    let r = banks::import_csv(&mut ctx.tx, ctx.company, &ctx.membership, id, text).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
pub struct StatusQuery {
    status: Option<String>,
}

pub async fn statement_lines(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Query(q): Query<StatusQuery>,
) -> Res<Json<Vec<StatementLine>>> {
    let r = banks::lines(&mut ctx.tx, &ctx.membership, id, q.status.as_deref()).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn candidates(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
) -> Res<Json<Vec<Candidate>>> {
    let r = banks::candidates(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatchBody {
    entry_id: Uuid,
    line_no: i32,
}

pub async fn match_line(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<MatchBody>,
) -> Res<Json<StatementLine>> {
    let r = banks::match_line(&mut ctx.tx, &ctx.membership, id, b.entry_id, b.line_no).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReasonBody {
    reason: String,
}

pub async fn ignore_line(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<ReasonBody>,
) -> Res<Json<StatementLine>> {
    let r = banks::ignore_line(&mut ctx.tx, &ctx.membership, id, &b.reason).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn reopen_line(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
) -> Res<Json<StatementLine>> {
    let r = banks::reopen_line(&mut ctx.tx, &ctx.membership, id).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}

pub async fn entry_from_line(
    mut ctx: CompanyContext,
    Path(id): Path<Uuid>,
    Json(b): Json<FromLine>,
) -> Res<Json<StatementLine>> {
    let r = banks::entry_from_line(&mut ctx.tx, ctx.company, &ctx.membership, id, b).await?;
    ctx.tx.commit().await?;
    Ok(Json(r))
}
