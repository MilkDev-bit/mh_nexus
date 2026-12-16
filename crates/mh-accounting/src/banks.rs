//! Cuentas bancarias, importación de estados de cuenta y conciliación.

use crate::entries::{self, EntryInput, LineInput};
use crate::{require, AccountingError};
use chrono::NaiveDate;
use mh_core::CompanyId;
use mh_db::{Membership, Tx};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::str::FromStr;
use uuid::Uuid;

pub const MAX_CSV_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_CSV_ROWS: usize = 5000;
/// Diferencia máxima de días para sugerir una coincidencia.
pub const MATCH_WINDOW_DAYS: i32 = 7;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct BankAccount {
    pub id: Uuid,
    pub name: String,
    pub bank_name: String,
    pub account_last4: String,
    pub ledger_account_id: Uuid,
    pub ledger_code: String,
    pub active: bool,
    /// Saldo en libros (pólizas contabilizadas en la cuenta contable del banco).
    pub ledger_balance: Decimal,
    /// Último saldo informado por el banco en el estado de cuenta, si lo trae.
    pub statement_balance: Option<Decimal>,
    pub pending_count: i64,
    pub pending_total: Decimal,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewBankAccount {
    pub name: String,
    pub bank_name: String,
    pub account_last4: String,
    pub ledger_account_id: Uuid,
}

const ACCOUNTS_SQL: &str = "\
SELECT b.id, b.name, b.bank_name, b.account_last4, b.ledger_account_id, a.code AS ledger_code, b.active, \
  coalesce((SELECT sum(l.debit - l.credit) FROM mh.journal_lines l \
            JOIN mh.journal_entries e ON e.company_id = l.company_id AND e.id = l.entry_id \
            WHERE l.company_id = b.company_id AND l.account_id = b.ledger_account_id \
              AND e.status = 'posted'), 0)::numeric(18,2) AS ledger_balance, \
  (SELECT s.balance FROM mh.bank_statement_lines s \
    WHERE s.company_id = b.company_id AND s.bank_account_id = b.id AND s.balance IS NOT NULL \
    ORDER BY s.line_date DESC, s.imported_at DESC LIMIT 1) AS statement_balance, \
  (SELECT count(*) FROM mh.bank_statement_lines s \
    WHERE s.company_id = b.company_id AND s.bank_account_id = b.id AND s.status = 'pending') AS pending_count, \
  coalesce((SELECT sum(s.amount) FROM mh.bank_statement_lines s \
    WHERE s.company_id = b.company_id AND s.bank_account_id = b.id AND s.status = 'pending'), 0)::numeric(18,2) AS pending_total \
FROM mh.bank_accounts b JOIN mh.accounts a ON a.company_id = b.company_id AND a.id = b.ledger_account_id";

pub async fn list_accounts(
    tx: &mut Tx,
    m: &Membership,
) -> Result<Vec<BankAccount>, AccountingError> {
    require(m)?;
    Ok(sqlx::query_as(&format!("{ACCOUNTS_SQL} ORDER BY b.name"))
        .fetch_all(&mut **tx)
        .await?)
}

pub async fn create_account(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    b: NewBankAccount,
) -> Result<BankAccount, AccountingError> {
    require(m)?;
    if b.account_last4.len() != 4 || !b.account_last4.bytes().all(|c| c.is_ascii_digit()) {
        return Err(AccountingError::Invalid(
            "solo los últimos 4 dígitos de la cuenta".into(),
        ));
    }
    let acc: Option<(bool, Option<String>)> =
        sqlx::query_as("SELECT postable, sat_code FROM mh.accounts WHERE id = $1 AND active")
            .bind(b.ledger_account_id)
            .fetch_optional(&mut **tx)
            .await?;
    match acc {
        Some((true, Some(sat))) if sat.starts_with("102") => {}
        Some(_) => {
            return Err(AccountingError::Invalid(
                "la cuenta contable debe ser de detalle y de bancos (agrupador 102)".into(),
            ))
        }
        None => {
            return Err(AccountingError::Invalid(
                "no existe la cuenta contable".into(),
            ))
        }
    }
    let (id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO mh.bank_accounts (company_id, name, bank_name, account_last4, ledger_account_id) \
         VALUES ($1, btrim($2), btrim($3), $4, $5) RETURNING id",
    )
    .bind(company.0)
    .bind(&b.name)
    .bind(&b.bank_name)
    .bind(&b.account_last4)
    .bind(b.ledger_account_id)
    .fetch_one(&mut **tx)
    .await?;
    account(tx, id).await
}

async fn account(tx: &mut Tx, id: Uuid) -> Result<BankAccount, AccountingError> {
    sqlx::query_as(&format!("{ACCOUNTS_SQL} WHERE b.id = $1"))
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(AccountingError::NotFound)
}

// ---------------------------------------------------------------------------
// Importación CSV
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedLine {
    pub date: NaiveDate,
    pub description: String,
    pub reference: Option<String>,
    /// + abono (depósito), − cargo (retiro).
    pub amount: Decimal,
    pub balance: Option<Decimal>,
}

fn split_csv_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out.into_iter().map(|s| s.trim().to_owned()).collect()
}

fn norm(h: &str) -> String {
    h.trim()
        .to_lowercase()
        .replace(['á'], "a")
        .replace(['é'], "e")
        .replace(['í'], "i")
        .replace(['ó'], "o")
        .replace(['ú'], "u")
}

fn parse_amount(s: &str) -> Result<Option<Decimal>, String> {
    let clean: String = s
        .chars()
        .filter(|c| !matches!(c, '$' | ',' | ' '))
        .collect();
    if clean.is_empty() {
        return Ok(None);
    }
    let d = Decimal::from_str(&clean).map_err(|_| format!("importe inválido: {s}"))?;
    if d.scale() > 2 {
        return Err(format!("importe con más de 2 decimales: {s}"));
    }
    Ok(Some(d))
}

fn parse_date(s: &str) -> Result<NaiveDate, String> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(s, "%d/%m/%Y"))
        .map_err(|_| format!("fecha inválida (AAAA-MM-DD o DD/MM/AAAA): {s}"))
}

/// Formato genérico con encabezados: fecha, descripcion (o concepto),
/// referencia, cargo (o retiro), abono (o deposito), saldo. Cargo y abono
/// van en columnas separadas y positivos. Cada banco exporta distinto: este
/// es el formato de entrada de Nexus; el adaptador por banco va aparte.
pub fn parse_csv(text: &str) -> Result<Vec<ParsedLine>, AccountingError> {
    if text.len() > MAX_CSV_BYTES {
        return Err(AccountingError::Invalid("archivo de más de 2 MB".into()));
    }
    let mut rows = text.lines().filter(|l| !l.trim().is_empty());
    let header = rows
        .next()
        .ok_or_else(|| AccountingError::Invalid("archivo vacío".into()))?;
    let cols: Vec<String> = split_csv_line(header.trim_start_matches('\u{feff}'))
        .iter()
        .map(|h| norm(h))
        .collect();
    let find = |names: &[&str]| cols.iter().position(|c| names.contains(&c.as_str()));
    let i_date = find(&["fecha"])
        .ok_or_else(|| AccountingError::Invalid("falta la columna fecha".into()))?;
    let i_desc = find(&["descripcion", "concepto"])
        .ok_or_else(|| AccountingError::Invalid("falta la columna descripcion".into()))?;
    let i_ref = find(&["referencia"]);
    let i_out = find(&["cargo", "retiro", "cargos", "retiros"]);
    let i_in = find(&["abono", "deposito", "abonos", "depositos"]);
    let i_bal = find(&["saldo"]);
    if i_out.is_none() && i_in.is_none() {
        return Err(AccountingError::Invalid(
            "faltan las columnas cargo/abono".into(),
        ));
    }
    let mut out = Vec::new();
    for (n, row) in rows.enumerate() {
        if n >= MAX_CSV_ROWS {
            return Err(AccountingError::Invalid(format!(
                "más de {MAX_CSV_ROWS} renglones"
            )));
        }
        let f = split_csv_line(row);
        let get = |i: Option<usize>| i.and_then(|i| f.get(i)).map(String::as_str).unwrap_or("");
        let err = |e: String| AccountingError::Invalid(format!("renglón {}: {e}", n + 2));
        let date = parse_date(get(Some(i_date))).map_err(err)?;
        let out_amt = parse_amount(get(i_out)).map_err(err)?.unwrap_or_default();
        let in_amt = parse_amount(get(i_in)).map_err(err)?.unwrap_or_default();
        if out_amt.is_sign_negative() || in_amt.is_sign_negative() {
            return Err(err("cargo y abono van positivos".into()));
        }
        let amount = in_amt - out_amt;
        if amount.is_zero() || (!out_amt.is_zero() && !in_amt.is_zero()) {
            return Err(err("cada renglón lleva cargo o abono".into()));
        }
        let description: String = get(Some(i_desc)).chars().take(300).collect();
        let reference =
            Some(get(i_ref).chars().take(100).collect::<String>()).filter(|s| !s.is_empty());
        out.push(ParsedLine {
            date,
            description,
            reference,
            amount,
            balance: parse_amount(get(i_bal)).map_err(err)?,
        });
    }
    Ok(out)
}

/// Huella estable: el mismo movimiento en dos importaciones da la misma.
/// La ocurrencia distingue movimientos idénticos el mismo día.
fn fingerprint(l: &ParsedLine, occurrence: u32) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(l.date.to_string());
    h.update([0]);
    h.update(l.amount.normalize().to_string());
    h.update([0]);
    h.update(l.reference.as_deref().unwrap_or(""));
    h.update([0]);
    h.update(l.description.trim().to_lowercase());
    h.update([0]);
    h.update(occurrence.to_le_bytes());
    h.finalize().to_vec()
}

#[derive(Debug, Serialize)]
pub struct ImportResult {
    pub import_id: Uuid,
    pub inserted: u64,
    pub duplicates: u64,
}

pub async fn import_csv(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    bank_account: Uuid,
    text: &str,
) -> Result<ImportResult, AccountingError> {
    require(m)?;
    account(tx, bank_account).await?;
    let lines = parse_csv(text)?;
    let import_id = Uuid::new_v4();
    let mut seen: HashMap<Vec<u8>, u32> = HashMap::new();
    let (mut inserted, mut duplicates) = (0u64, 0u64);
    for l in &lines {
        let base = fingerprint(l, 0);
        let occ = seen.entry(base).or_insert(0);
        let fp = fingerprint(l, *occ);
        *occ += 1;
        let r = sqlx::query(
            "INSERT INTO mh.bank_statement_lines \
             (company_id, bank_account_id, line_date, description, reference, amount, balance, \
              import_id, fingerprint, imported_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, mh.current_user_id()) \
             ON CONFLICT (company_id, bank_account_id, fingerprint) DO NOTHING",
        )
        .bind(company.0)
        .bind(bank_account)
        .bind(l.date)
        .bind(&l.description)
        .bind(&l.reference)
        .bind(l.amount)
        .bind(l.balance)
        .bind(import_id)
        .bind(&fp)
        .execute(&mut **tx)
        .await?;
        if r.rows_affected() == 1 {
            inserted += 1;
        } else {
            duplicates += 1;
        }
    }
    Ok(ImportResult {
        import_id,
        inserted,
        duplicates,
    })
}

// ---------------------------------------------------------------------------
// Conciliación
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct StatementLine {
    pub id: Uuid,
    pub line_date: NaiveDate,
    pub description: String,
    pub reference: Option<String>,
    pub amount: Decimal,
    pub balance: Option<Decimal>,
    pub status: String,
    pub matched_entry_id: Option<Uuid>,
    pub matched_line_no: Option<i32>,
    pub matched_folio: Option<String>,
    pub ignore_reason: Option<String>,
}

const LINES_SQL: &str = "\
SELECT s.id, s.line_date, s.description, s.reference, s.amount, s.balance, s.status, \
       s.matched_entry_id, s.matched_line_no, \
       CASE WHEN e.id IS NOT NULL THEN e.kind || ' ' || e.folio END AS matched_folio, s.ignore_reason \
FROM mh.bank_statement_lines s \
LEFT JOIN mh.journal_entries e ON e.company_id = s.company_id AND e.id = s.matched_entry_id";

pub async fn lines(
    tx: &mut Tx,
    m: &Membership,
    bank_account: Uuid,
    status: Option<&str>,
) -> Result<Vec<StatementLine>, AccountingError> {
    require(m)?;
    Ok(sqlx::query_as(&format!(
        "{LINES_SQL} WHERE s.bank_account_id = $1 AND ($2::text IS NULL OR s.status = $2) \
         ORDER BY s.line_date DESC, s.imported_at DESC LIMIT 2000"
    ))
    .bind(bank_account)
    .bind(status)
    .fetch_all(&mut **tx)
    .await?)
}

async fn line(tx: &mut Tx, id: Uuid) -> Result<StatementLine, AccountingError> {
    sqlx::query_as(&format!("{LINES_SQL} WHERE s.id = $1"))
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(AccountingError::NotFound)
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Candidate {
    pub entry_id: Uuid,
    pub line_no: i32,
    pub kind: String,
    pub folio: i64,
    pub entry_date: NaiveDate,
    pub concept: String,
    pub amount: Decimal,
    pub days_apart: i32,
}

/// Renglones contables que pueden corresponder a un movimiento del banco.
pub async fn candidates(
    tx: &mut Tx,
    m: &Membership,
    statement_line: Uuid,
) -> Result<Vec<Candidate>, AccountingError> {
    require(m)?;
    Ok(sqlx::query_as(
        "SELECT l.entry_id, l.line_no, e.kind, e.folio, e.entry_date, e.concept, \
                (l.debit - l.credit)::numeric(18,2) AS amount, abs(e.entry_date - s.line_date) AS days_apart \
         FROM mh.bank_statement_lines s \
         JOIN mh.bank_accounts b ON b.company_id = s.company_id AND b.id = s.bank_account_id \
         JOIN mh.journal_lines l ON l.company_id = s.company_id AND l.account_id = b.ledger_account_id \
         JOIN mh.journal_entries e ON e.company_id = l.company_id AND e.id = l.entry_id \
         WHERE s.id = $1 AND e.status = 'posted' AND (l.debit - l.credit) = s.amount \
           AND abs(e.entry_date - s.line_date) <= $2 \
           AND NOT EXISTS (SELECT 1 FROM mh.bank_statement_lines o \
                           WHERE o.company_id = l.company_id AND o.matched_entry_id = l.entry_id \
                             AND o.matched_line_no = l.line_no) \
         ORDER BY days_apart, e.entry_date LIMIT 20",
    )
    .bind(statement_line)
    .bind(MATCH_WINDOW_DAYS)
    .fetch_all(&mut **tx)
    .await?)
}

async fn require_pending(tx: &mut Tx, id: Uuid) -> Result<(), AccountingError> {
    let (status,): (String,) =
        sqlx::query_as("SELECT status FROM mh.bank_statement_lines WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(AccountingError::NotFound)?;
    if status != "pending" {
        return Err(AccountingError::Conflict(
            "el movimiento ya fue resuelto".into(),
        ));
    }
    Ok(())
}

pub async fn match_line(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
    entry_id: Uuid,
    line_no: i32,
) -> Result<StatementLine, AccountingError> {
    require(m)?;
    require_pending(tx, id).await?;
    sqlx::query(
        "UPDATE mh.bank_statement_lines SET status = 'matched', matched_entry_id = $2, matched_line_no = $3 \
         WHERE id = $1",
    )
    .bind(id)
    .bind(entry_id)
    .bind(line_no)
    .execute(&mut **tx)
    .await?;
    line(tx, id).await
}

pub async fn ignore_line(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
    reason: &str,
) -> Result<StatementLine, AccountingError> {
    require(m)?;
    let reason = reason.trim();
    if reason.is_empty() || reason.chars().count() > 200 {
        return Err(AccountingError::Invalid(
            "motivo de 1 a 200 caracteres".into(),
        ));
    }
    require_pending(tx, id).await?;
    sqlx::query(
        "UPDATE mh.bank_statement_lines SET status = 'ignored', ignore_reason = $2 WHERE id = $1",
    )
    .bind(id)
    .bind(reason)
    .execute(&mut **tx)
    .await?;
    line(tx, id).await
}

pub async fn reopen_line(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
) -> Result<StatementLine, AccountingError> {
    require(m)?;
    sqlx::query(
        "UPDATE mh.bank_statement_lines SET status = 'pending', matched_entry_id = NULL, \
         matched_line_no = NULL, ignore_reason = NULL WHERE id = $1 AND status <> 'pending'",
    )
    .bind(id)
    .execute(&mut **tx)
    .await?;
    line(tx, id).await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FromLine {
    pub counter_account_id: Uuid,
    pub concept: Option<String>,
}

/// Movimiento sin póliza (p. ej. comisión bancaria): crea la póliza, la
/// contabiliza y concilia en un paso.
pub async fn entry_from_line(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    id: Uuid,
    f: FromLine,
) -> Result<StatementLine, AccountingError> {
    require(m)?;
    require_pending(tx, id).await?;
    let (bank_ledger, date, amount, desc): (Uuid, NaiveDate, Decimal, String) = sqlx::query_as(
        "SELECT b.ledger_account_id, s.line_date, s.amount, s.description \
         FROM mh.bank_statement_lines s JOIN mh.bank_accounts b \
           ON b.company_id = s.company_id AND b.id = s.bank_account_id WHERE s.id = $1",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    let abs = amount.abs();
    let (kind, bank, counter) = if amount.is_sign_positive() {
        ("ingreso", (abs, Decimal::ZERO), (Decimal::ZERO, abs))
    } else {
        ("egreso", (Decimal::ZERO, abs), (abs, Decimal::ZERO))
    };
    let concept = f
        .concept
        .filter(|c| !c.trim().is_empty())
        .unwrap_or_else(|| format!("Banco: {desc}"));
    let e = entries::create(
        tx,
        company,
        m,
        EntryInput {
            kind: kind.into(),
            entry_date: date,
            concept: concept.chars().take(300).collect(),
            lines: vec![
                LineInput {
                    account_id: bank_ledger,
                    debit: bank.0,
                    credit: bank.1,
                    description: None,
                    project_id: None,
                },
                LineInput {
                    account_id: f.counter_account_id,
                    debit: counter.0,
                    credit: counter.1,
                    description: None,
                    project_id: None,
                },
            ],
        },
    )
    .await?;
    sqlx::query("UPDATE mh.journal_entries SET status = 'posted' WHERE id = $1")
        .bind(e.summary.id)
        .execute(&mut **tx)
        .await?;
    match_line(tx, m, id, e.summary.id, 1).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn parses_generic_csv_with_quotes_and_both_date_formats() {
        let csv = "\u{feff}Fecha,Descripción,Referencia,Cargo,Abono,Saldo\n\
                   2026-12-01,\"Depósito cliente, obra 1\",REF1,,\"$1,160.00\",10160.00\n\
                   02/12/2026,Comisión,,17.40,,10142.60\n";
        let r = parse_csv(csv).expect("ok");
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].description, "Depósito cliente, obra 1");
        assert_eq!(r[0].amount, dec!(1160.00));
        assert_eq!(r[1].amount, dec!(-17.40));
        assert_eq!(r[1].date, NaiveDate::from_ymd_opt(2026, 12, 2).expect("d"));
        assert_eq!(r[1].balance, Some(dec!(10142.60)));
    }

    #[test]
    fn rejects_bad_rows() {
        assert!(parse_csv("fecha,descripcion,cargo,abono\n2026-12-01,x,10,5\n").is_err());
        assert!(parse_csv("fecha,descripcion,cargo,abono\n2026-12-01,x,1.005,\n").is_err());
        assert!(parse_csv("fecha,descripcion,cargo,abono\n31/02/2026,x,1,\n").is_err());
        assert!(parse_csv("fecha,cargo\n").is_err());
    }

    #[test]
    fn identical_rows_get_distinct_fingerprints_by_occurrence() {
        let l = ParsedLine {
            date: NaiveDate::from_ymd_opt(2026, 12, 1).expect("d"),
            description: "Comisión".into(),
            reference: None,
            amount: dec!(-17.40),
            balance: None,
        };
        assert_ne!(fingerprint(&l, 0), fingerprint(&l, 1));
        assert_eq!(fingerprint(&l, 0), fingerprint(&l.clone(), 0));
    }
}
