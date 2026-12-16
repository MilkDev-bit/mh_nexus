//! Balanza de comprobación mensual.

use crate::{require, AccountingError};
use mh_db::{Membership, Tx};
use rust_decimal::Decimal;
use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct TrialRow {
    pub account_id: Uuid,
    pub code: String,
    pub name: String,
    pub nature: String,
    pub sat_code: Option<String>,
    pub opening: Decimal,
    pub debits: Decimal,
    pub credits: Decimal,
    pub closing: Decimal,
}

#[derive(Debug, Serialize)]
pub struct TrialBalance {
    pub year: i32,
    pub month: i32,
    pub rows: Vec<TrialRow>,
    pub total_debits: Decimal,
    pub total_credits: Decimal,
    /// Cargos = abonos: siempre debe ser verdadero.
    pub balanced: bool,
}

pub async fn trial_balance(
    tx: &mut Tx,
    m: &Membership,
    year: i32,
    month: i32,
) -> Result<TrialBalance, AccountingError> {
    require(m)?;
    if !(1..=12).contains(&month) || !(2000..=2100).contains(&year) {
        return Err(AccountingError::Invalid("periodo inválido".into()));
    }
    let rows: Vec<TrialRow> = sqlx::query_as(
        "SELECT account_id, code, name, nature::text AS nature, sat_code, \
                opening::numeric(18,2) AS opening, debits::numeric(18,2) AS debits, \
                credits::numeric(18,2) AS credits, closing::numeric(18,2) AS closing \
         FROM mh.trial_balance($1, $2)",
    )
    .bind(year)
    .bind(month)
    .fetch_all(&mut **tx)
    .await?;
    let total_debits: Decimal = rows.iter().map(|r| r.debits).sum();
    let total_credits: Decimal = rows.iter().map(|r| r.credits).sum();
    Ok(TrialBalance {
        year,
        month,
        balanced: total_debits == total_credits,
        rows,
        total_debits,
        total_credits,
    })
}
