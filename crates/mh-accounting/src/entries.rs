//! Pólizas: borrador → contabilizada. Lo contabilizado no se edita: se
//! revierte con otra póliza (renglones invertidos) en un periodo abierto.

use crate::{require, AccountingError};
use chrono::{DateTime, NaiveDate, Utc};
use mh_core::{CompanyId, UserId};
use mh_db::{Membership, Tx};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_LINES: usize = 500;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineInput {
    pub account_id: Uuid,
    #[serde(default)]
    pub debit: Decimal,
    #[serde(default)]
    pub credit: Decimal,
    pub description: Option<String>,
    pub project_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryInput {
    pub kind: String,
    pub entry_date: NaiveDate,
    pub concept: String,
    pub lines: Vec<LineInput>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct EntrySummary {
    pub id: Uuid,
    pub kind: String,
    pub folio: Option<i64>,
    pub entry_date: NaiveDate,
    pub concept: String,
    pub status: String,
    pub source: String,
    pub total: Decimal,
    pub reversal_of: Option<Uuid>,
    pub reversed_by: Option<Uuid>,
    pub posted_at: Option<DateTime<Utc>>,
    pub row_version: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct EntryLine {
    pub line_no: i32,
    pub account_id: Uuid,
    pub account_code: String,
    pub account_name: String,
    pub debit: Decimal,
    pub credit: Decimal,
    pub description: Option<String>,
    pub project_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct Entry {
    #[serde(flatten)]
    pub summary: EntrySummary,
    pub lines: Vec<EntryLine>,
}

const SUMMARY: &str = "\
SELECT e.id, e.kind, e.folio, e.entry_date, e.concept, e.status, e.source, \
       coalesce((SELECT sum(l.debit) FROM mh.journal_lines l \
                 WHERE l.company_id = e.company_id AND l.entry_id = e.id), 0)::numeric(18,2) AS total, \
       e.reversal_of, e.reversed_by, e.posted_at, e.row_version \
FROM mh.journal_entries e";

fn validate(i: &EntryInput) -> Result<(), AccountingError> {
    if !["ingreso", "egreso", "diario"].contains(&i.kind.as_str()) {
        return Err(AccountingError::Invalid(
            "tipo: ingreso, egreso o diario".into(),
        ));
    }
    if i.concept.trim().is_empty() || i.concept.chars().count() > 300 {
        return Err(AccountingError::Invalid(
            "concepto de 1 a 300 caracteres".into(),
        ));
    }
    if i.lines.is_empty() || i.lines.len() > MAX_LINES {
        return Err(AccountingError::Invalid(format!(
            "de 1 a {MAX_LINES} renglones"
        )));
    }
    for (n, l) in i.lines.iter().enumerate() {
        let ok_amount = |d: &Decimal| !d.is_sign_negative() && d.scale() <= 2;
        if !ok_amount(&l.debit) || !ok_amount(&l.credit) {
            return Err(AccountingError::Invalid(format!(
                "renglón {}: importes positivos con máximo 2 decimales",
                n + 1
            )));
        }
        if l.debit.is_zero() == l.credit.is_zero() {
            return Err(AccountingError::Invalid(format!(
                "renglón {}: lleva cargo o abono, no ambos",
                n + 1
            )));
        }
    }
    Ok(())
}

async fn insert_lines(
    tx: &mut Tx,
    company: CompanyId,
    entry: Uuid,
    lines: &[LineInput],
) -> Result<(), AccountingError> {
    for (n, l) in lines.iter().enumerate() {
        sqlx::query(
            "INSERT INTO mh.journal_lines \
             (company_id, entry_id, line_no, account_id, debit, credit, description, project_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(company.0)
        .bind(entry)
        .bind(i32::try_from(n + 1).unwrap_or(i32::MAX))
        .bind(l.account_id)
        .bind(l.debit)
        .bind(l.credit)
        .bind(
            l.description
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        )
        .bind(l.project_id)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

pub async fn create(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    i: EntryInput,
) -> Result<Entry, AccountingError> {
    create_with_source(tx, company, m, i, "manual").await
}

/// Igual que [`create`], marcando el origen (`manual`, `bank`, `payroll`).
pub async fn create_with_source(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    i: EntryInput,
    source: &str,
) -> Result<Entry, AccountingError> {
    require(m)?;
    validate(&i)?;
    let (id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO mh.journal_entries (company_id, kind, entry_date, concept, source, created_by) \
         VALUES ($1, $2, $3, btrim($4), $5, mh.current_user_id()) RETURNING id",
    )
    .bind(company.0)
    .bind(&i.kind)
    .bind(i.entry_date)
    .bind(&i.concept)
    .bind(source)
    .fetch_one(&mut **tx)
    .await?;
    insert_lines(tx, company, id, &i.lines).await?;
    get(tx, m, id).await
}

async fn lock(tx: &mut Tx, id: Uuid) -> Result<(String, i64), AccountingError> {
    sqlx::query_as("SELECT status, row_version FROM mh.journal_entries WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(AccountingError::NotFound)
}

fn check_version(current: i64, expected: i64) -> Result<(), AccountingError> {
    if current == expected {
        Ok(())
    } else {
        Err(AccountingError::Conflict("version_desactualizada".into()))
    }
}

/// Reemplaza encabezado y renglones de un borrador.
pub async fn update_draft(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    id: Uuid,
    row_version: i64,
    i: EntryInput,
) -> Result<Entry, AccountingError> {
    require(m)?;
    validate(&i)?;
    let (status, v) = lock(tx, id).await?;
    check_version(v, row_version)?;
    if status != "draft" {
        return Err(AccountingError::Conflict(
            "la póliza ya está contabilizada: no se modifica".into(),
        ));
    }
    sqlx::query("DELETE FROM mh.journal_lines WHERE entry_id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "UPDATE mh.journal_entries SET kind = $2, entry_date = $3, concept = btrim($4) WHERE id = $1",
    )
    .bind(id)
    .bind(&i.kind)
    .bind(i.entry_date)
    .bind(&i.concept)
    .execute(&mut **tx)
    .await?;
    insert_lines(tx, company, id, &i.lines).await?;
    get(tx, m, id).await
}

pub async fn delete_draft(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
    row_version: i64,
) -> Result<(), AccountingError> {
    require(m)?;
    let (_, v) = lock(tx, id).await?;
    check_version(v, row_version)?;
    sqlx::query("DELETE FROM mh.journal_entries WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub async fn post(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
    row_version: i64,
) -> Result<Entry, AccountingError> {
    require(m)?;
    let (status, v) = lock(tx, id).await?;
    check_version(v, row_version)?;
    if status != "draft" {
        return Err(AccountingError::Conflict(
            "la póliza ya está contabilizada".into(),
        ));
    }
    sqlx::query("UPDATE mh.journal_entries SET status = 'posted' WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    get(tx, m, id).await
}

/// Revierte una póliza contabilizada con otra de renglones invertidos.
pub async fn reverse(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    _user: UserId,
    id: Uuid,
    entry_date: NaiveDate,
    reason: &str,
) -> Result<Entry, AccountingError> {
    require(m)?;
    let reason = reason.trim();
    if reason.is_empty() || reason.chars().count() > 200 {
        return Err(AccountingError::Invalid(
            "motivo de 1 a 200 caracteres".into(),
        ));
    }
    let orig = get(tx, m, id).await?;
    if orig.summary.status != "posted" {
        return Err(AccountingError::Conflict(
            "un borrador se borra o se corrige; no se revierte".into(),
        ));
    }
    if orig.summary.reversed_by.is_some() || orig.summary.reversal_of.is_some() {
        return Err(AccountingError::Conflict(
            "la póliza ya fue revertida o es una reversión".into(),
        ));
    }
    let concept: String = format!(
        "Reversión de {} {}: {reason}",
        orig.summary.kind,
        orig.summary.folio.unwrap_or_default()
    )
    .chars()
    .take(300)
    .collect();
    let (rid,): (Uuid,) = sqlx::query_as(
        "INSERT INTO mh.journal_entries (company_id, kind, entry_date, concept, reversal_of, created_by) \
         VALUES ($1, $2, $3, $4, $5, mh.current_user_id()) RETURNING id",
    )
    .bind(company.0)
    .bind(&orig.summary.kind)
    .bind(entry_date)
    .bind(&concept)
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    let lines: Vec<LineInput> = orig
        .lines
        .iter()
        .map(|l| LineInput {
            account_id: l.account_id,
            debit: l.credit,
            credit: l.debit,
            description: l.description.clone(),
            project_id: l.project_id,
        })
        .collect();
    insert_lines(tx, company, rid, &lines).await?;
    sqlx::query("UPDATE mh.journal_entries SET status = 'posted' WHERE id = $1")
        .bind(rid)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE mh.journal_entries SET reversed_by = $2 WHERE id = $1")
        .bind(id)
        .bind(rid)
        .execute(&mut **tx)
        .await?;
    get(tx, m, rid).await
}

pub async fn get(tx: &mut Tx, m: &Membership, id: Uuid) -> Result<Entry, AccountingError> {
    require(m)?;
    let summary: EntrySummary = sqlx::query_as(&format!("{SUMMARY} WHERE e.id = $1"))
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(AccountingError::NotFound)?;
    let lines = sqlx::query_as(
        "SELECT l.line_no, l.account_id, a.code AS account_code, a.name AS account_name, \
                l.debit::numeric(18,2) AS debit, l.credit::numeric(18,2) AS credit, l.description, l.project_id \
         FROM mh.journal_lines l JOIN mh.accounts a ON a.company_id = l.company_id AND a.id = l.account_id \
         WHERE l.entry_id = $1 ORDER BY l.line_no",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(Entry { summary, lines })
}

pub async fn list(
    tx: &mut Tx,
    m: &Membership,
    year: i32,
    month: i32,
) -> Result<Vec<EntrySummary>, AccountingError> {
    require(m)?;
    Ok(sqlx::query_as(&format!(
        "{SUMMARY} WHERE extract(year FROM e.entry_date) = $1 AND extract(month FROM e.entry_date) = $2 \
         ORDER BY e.entry_date DESC, e.kind, e.folio DESC NULLS FIRST LIMIT 1000"
    ))
    .bind(year)
    .bind(month)
    .fetch_all(&mut **tx)
    .await?)
}
