//! Periodos mensuales: cerrar (Contabilidad/admin) y reabrir (solo admin).

use crate::{require, AccountingError};
use mh_core::CompanyId;
use mh_db::{Membership, Tx};
use serde::Serialize;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Period {
    pub year: i32,
    pub month: i32,
    pub status: String,
}

pub async fn list(tx: &mut Tx, m: &Membership) -> Result<Vec<Period>, AccountingError> {
    require(m)?;
    Ok(sqlx::query_as(
        "SELECT year, month, status FROM mh.fiscal_periods ORDER BY year DESC, month DESC",
    )
    .fetch_all(&mut **tx)
    .await?)
}

pub async fn set_status(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    year: i32,
    month: i32,
    open: bool,
) -> Result<Period, AccountingError> {
    require(m)?;
    if !(1..=12).contains(&month) || !(2000..=2100).contains(&year) {
        return Err(AccountingError::Invalid("periodo inválido".into()));
    }
    if !open {
        let (drafts,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM mh.journal_entries WHERE status = 'draft' \
             AND extract(year FROM entry_date) = $1 AND extract(month FROM entry_date) = $2",
        )
        .bind(year)
        .bind(month)
        .fetch_one(&mut **tx)
        .await?;
        if drafts > 0 {
            return Err(AccountingError::Conflict(format!(
                "hay {drafts} póliza(s) en borrador en el periodo"
            )));
        }
    }
    Ok(sqlx::query_as(
        "INSERT INTO mh.fiscal_periods (company_id, year, month, status) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (company_id, year, month) DO UPDATE SET status = EXCLUDED.status \
         RETURNING year, month, status",
    )
    .bind(company.0)
    .bind(year)
    .bind(month)
    .bind(if open { "open" } else { "closed" })
    .fetch_one(&mut **tx)
    .await?)
}
