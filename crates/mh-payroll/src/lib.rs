//! Nómina: importación de los CFDI de nómina que timbra CONTPAQi Nóminas,
//! cuadre contra el neto que reporta CONTPAQi y póliza contable.
//!
//! * RH (y admin) importa y ve los recibos por persona.
//! * Contabilidad ve solo los totales por nómina y genera la póliza
//!   (borrador: la revisa y la contabiliza en Contabilidad).
//! * RH reparte a mano la percepción de cada recibo entre obras; ese reparto
//!   entra a la rentabilidad como concepto `nomina` (decisión del usuario:
//!   la nómina cuenta como costo de RH, repartida en Nexus). La rentabilidad
//!   solo ve el total por obra y nómina, nunca a las personas.
//!
//! Reglas duras en `013_payroll.sql`.

pub mod cfdi_nomina;

use chrono::{DateTime, NaiveDate, Utc};
use mh_accounting::entries::{self, EntryInput, LineInput};
use mh_core::{CompanyId, Role};
use mh_db::{Membership, Tx};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub use mh_sales::SalesError as PayrollError;

pub const HR_ROLES: &[Role] = &[Role::Hr];
pub const READ_ROLES: &[Role] = &[Role::Hr, Role::Accounting];

fn require(m: &Membership, roles: &[Role]) -> Result<(), PayrollError> {
    if m.has_any_role(roles) {
        Ok(())
    } else {
        Err(PayrollError::Forbidden)
    }
}

// ---------------------------------------------------------------------
// Importación
// ---------------------------------------------------------------------

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImportStatus {
    Imported,
    Duplicate,
}

#[derive(Debug, Serialize)]
pub struct ImportResult {
    pub status: ImportStatus,
    pub receipt_id: Uuid,
    pub run_id: Uuid,
    pub sat_uuid: Uuid,
    pub employee_name: String,
    pub net: Decimal,
    pub issues: Vec<String>,
}

/// Importa un XML. Idempotente por UUID del SAT. El RFC emisor debe ser el
/// de la razón social activa: un recibo de otra empresa se rechaza.
pub async fn import_xml(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    xml: &[u8],
) -> Result<ImportResult, PayrollError> {
    require(m, HR_ROLES)?;
    let p = cfdi_nomina::parse(xml).map_err(PayrollError::Invalid)?;
    let (company_rfc,): (String,) =
        sqlx::query_as("SELECT rfc::text FROM mh.companies WHERE id = $1")
            .bind(company.0)
            .fetch_one(&mut **tx)
            .await?;
    if !company_rfc.eq_ignore_ascii_case(&p.issuer_rfc) {
        return Err(PayrollError::Invalid(format!(
            "el recibo es de otro patrón (RFC emisor {}); cambia a esa razón social para importarlo",
            p.issuer_rfc
        )));
    }

    let existing: Option<(Uuid, Uuid, String, Decimal, Vec<String>)> = sqlx::query_as(
        "SELECT r.id, r.run_id, e.name, r.net, r.issues FROM mh.payroll_receipts r \
         JOIN mh.payroll_employees e ON e.company_id = r.company_id AND e.id = r.employee_id \
         WHERE r.sat_uuid = $1",
    )
    .bind(p.sat_uuid)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((receipt_id, run_id, employee_name, net, issues)) = existing {
        return Ok(ImportResult {
            status: ImportStatus::Duplicate,
            receipt_id,
            run_id,
            sat_uuid: p.sat_uuid,
            employee_name,
            net,
            issues,
        });
    }

    let (employee_id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO mh.payroll_employees \
           (company_id, rfc, curp, name, employee_number, nss, department, position) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
         ON CONFLICT (company_id, rfc) DO UPDATE SET \
           curp = coalesce(EXCLUDED.curp, mh.payroll_employees.curp), \
           name = EXCLUDED.name, \
           employee_number = coalesce(EXCLUDED.employee_number, mh.payroll_employees.employee_number), \
           nss = coalesce(EXCLUDED.nss, mh.payroll_employees.nss), \
           department = coalesce(EXCLUDED.department, mh.payroll_employees.department), \
           position = coalesce(EXCLUDED.position, mh.payroll_employees.position), \
           updated_at = now() \
         RETURNING id",
    )
    .bind(company.0)
    .bind(&p.employee_rfc)
    .bind(&p.curp)
    .bind(&p.employee_name)
    .bind(&p.employee_number)
    .bind(&p.nss)
    .bind(&p.department)
    .bind(&p.position)
    .fetch_one(&mut **tx)
    .await?;

    sqlx::query(
        "INSERT INTO mh.payroll_runs (company_id, payroll_type, period_start, period_end, payment_date) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (company_id, payroll_type, period_start, period_end, payment_date) DO NOTHING",
    )
    .bind(company.0)
    .bind(p.payroll_type.to_string())
    .bind(p.period_start)
    .bind(p.period_end)
    .bind(p.payment_date)
    .execute(&mut **tx)
    .await?;
    let (run_id,): (Uuid,) = sqlx::query_as(
        "SELECT id FROM mh.payroll_runs WHERE payroll_type = $1 AND period_start = $2 \
           AND period_end = $3 AND payment_date = $4",
    )
    .bind(p.payroll_type.to_string())
    .bind(p.period_start)
    .bind(p.period_end)
    .bind(p.payment_date)
    .fetch_one(&mut **tx)
    .await?;

    let sha = Sha256::digest(xml).to_vec();
    let (receipt_id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO mh.payroll_receipts (company_id, run_id, employee_id, sat_uuid, xml_sha256, \
           days_paid, perceptions, other_payments, deductions, isr_withheld, imss_withheld, net, \
           daily_salary, issues, imported_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, mh.current_user_id()) \
         RETURNING id",
    )
    .bind(company.0)
    .bind(run_id)
    .bind(employee_id)
    .bind(p.sat_uuid)
    .bind(&sha)
    .bind(p.days_paid)
    .bind(p.perceptions)
    .bind(p.other_payments)
    .bind(p.deductions)
    .bind(p.isr_withheld)
    .bind(p.imss_withheld)
    .bind(p.net)
    .bind(p.daily_salary)
    .bind(&p.issues)
    .fetch_one(&mut **tx)
    .await?;

    for (i, l) in p.lines.iter().enumerate() {
        sqlx::query(
            "INSERT INTO mh.payroll_receipt_lines (company_id, receipt_id, line_no, kind, sat_type, \
               code, concept, taxed, exempt, amount) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(company.0)
        .bind(receipt_id)
        .bind(i32::try_from(i + 1).unwrap_or(i32::MAX))
        .bind(l.kind.to_string())
        .bind(&l.sat_type)
        .bind(&l.code)
        .bind(&l.concept)
        .bind(l.taxed)
        .bind(l.exempt)
        .bind(l.amount)
        .execute(&mut **tx)
        .await?;
    }

    Ok(ImportResult {
        status: ImportStatus::Imported,
        receipt_id,
        run_id,
        sat_uuid: p.sat_uuid,
        employee_name: p.employee_name,
        net: p.net,
        issues: p.issues,
    })
}

// ---------------------------------------------------------------------
// Consultas
// ---------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Run {
    pub id: Uuid,
    pub payroll_type: String,
    pub period_start: NaiveDate,
    pub period_end: NaiveDate,
    pub payment_date: NaiveDate,
    pub receipt_count: i32,
    pub perceptions: Decimal,
    pub other_payments: Decimal,
    pub deductions: Decimal,
    pub isr_withheld: Decimal,
    pub imss_withheld: Decimal,
    pub net: Decimal,
    pub control_net: Option<Decimal>,
    /// `control_net - net`; `None` sin neto de control.
    pub control_difference: Option<Decimal>,
    pub entry_id: Option<Uuid>,
    pub entry_status: Option<String>,
    pub created_at: DateTime<Utc>,
}

const RUN: &str = "\
SELECT r.id, r.payroll_type::text, r.period_start, r.period_end, r.payment_date, r.receipt_count, \
       r.perceptions, r.other_payments, r.deductions, r.isr_withheld, r.imss_withheld, r.net, \
       r.control_net, (r.control_net - r.net)::numeric(18,2) AS control_difference, r.entry_id, \
       (SELECT e.status FROM mh.journal_entries e WHERE e.company_id = r.company_id AND e.id = r.entry_id) \
         AS entry_status, \
       r.created_at \
FROM mh.payroll_runs r";

pub async fn list_runs(tx: &mut Tx, m: &Membership) -> Result<Vec<Run>, PayrollError> {
    require(m, READ_ROLES)?;
    Ok(sqlx::query_as(&format!(
        "{RUN} ORDER BY r.payment_date DESC, r.period_start DESC LIMIT 200"
    ))
    .fetch_all(&mut **tx)
    .await?)
}

pub async fn get_run(tx: &mut Tx, m: &Membership, id: Uuid) -> Result<Run, PayrollError> {
    require(m, READ_ROLES)?;
    sqlx::query_as(&format!("{RUN} WHERE r.id = $1"))
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(PayrollError::NotFound)
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Receipt {
    pub id: Uuid,
    pub sat_uuid: Uuid,
    pub employee_id: Uuid,
    pub employee_name: String,
    pub employee_rfc: String,
    pub employee_number: Option<String>,
    pub department: Option<String>,
    pub days_paid: Decimal,
    pub perceptions: Decimal,
    pub other_payments: Decimal,
    pub deductions: Decimal,
    pub isr_withheld: Decimal,
    pub imss_withheld: Decimal,
    pub net: Decimal,
    pub issues: Vec<String>,
    pub status: String,
    pub cancel_reason: Option<String>,
    /// Parte de la percepción ya repartida entre obras.
    pub allocated: Decimal,
}

/// Recibos por persona: solo RH/admin (la RLS exige lo mismo).
pub async fn receipts(
    tx: &mut Tx,
    m: &Membership,
    run_id: Uuid,
) -> Result<Vec<Receipt>, PayrollError> {
    require(m, HR_ROLES)?;
    Ok(sqlx::query_as(
        "SELECT r.id, r.sat_uuid, r.employee_id, e.name AS employee_name, e.rfc AS employee_rfc, \
                e.employee_number, e.department, r.days_paid, r.perceptions, r.other_payments, \
                r.deductions, r.isr_withheld, r.imss_withheld, r.net, r.issues, r.status, r.cancel_reason, \
                coalesce((SELECT sum(a.amount) FROM mh.payroll_allocations a \
                           WHERE a.company_id = r.company_id AND a.receipt_id = r.id), 0) AS allocated \
         FROM mh.payroll_receipts r \
         JOIN mh.payroll_employees e ON e.company_id = r.company_id AND e.id = r.employee_id \
         WHERE r.run_id = $1 ORDER BY e.name",
    )
    .bind(run_id)
    .fetch_all(&mut **tx)
    .await?)
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ReceiptLine {
    pub line_no: i32,
    pub kind: String,
    pub sat_type: String,
    pub code: String,
    pub concept: String,
    pub taxed: Decimal,
    pub exempt: Decimal,
    pub amount: Decimal,
}

pub async fn receipt_lines(
    tx: &mut Tx,
    m: &Membership,
    receipt_id: Uuid,
) -> Result<Vec<ReceiptLine>, PayrollError> {
    require(m, HR_ROLES)?;
    Ok(sqlx::query_as(
        "SELECT line_no, kind::text, sat_type, code, concept, taxed, exempt, amount \
         FROM mh.payroll_receipt_lines WHERE receipt_id = $1 ORDER BY line_no",
    )
    .bind(receipt_id)
    .fetch_all(&mut **tx)
    .await?)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelReceipt {
    pub reason: String,
}

/// Cuando el CFDI se canceló en CONTPAQi/SAT: sale de los totales.
pub async fn cancel_receipt(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
    c: CancelReceipt,
) -> Result<(), PayrollError> {
    require(m, HR_ROLES)?;
    let reason = c.reason.trim();
    if !(3..=300).contains(&reason.chars().count()) {
        return Err(PayrollError::Invalid("motivo de 3 a 300 caracteres".into()));
    }
    let n = sqlx::query(
        "UPDATE mh.payroll_receipts SET status = 'cancelled', cancel_reason = $2 \
         WHERE id = $1 AND status = 'active'",
    )
    .bind(id)
    .bind(reason)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(PayrollError::Conflict(
            "el recibo no existe o ya está cancelado".into(),
        ));
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlNet {
    /// Neto total de la lista de raya de CONTPAQi; `null` lo borra.
    pub control_net: Option<Decimal>,
}

pub async fn set_control_net(
    tx: &mut Tx,
    m: &Membership,
    run_id: Uuid,
    c: ControlNet,
) -> Result<Run, PayrollError> {
    require(m, HR_ROLES)?;
    if let Some(v) = c.control_net {
        if v.is_sign_negative() || v.scale() > 2 {
            return Err(PayrollError::Invalid("neto de control inválido".into()));
        }
    }
    let n = sqlx::query("UPDATE mh.payroll_runs SET control_net = $2 WHERE id = $1")
        .bind(run_id)
        .bind(c.control_net)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(PayrollError::NotFound);
    }
    get_run(tx, m, run_id).await
}

// ---------------------------------------------------------------------
// Póliza
// ---------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryAccounts {
    /// Cargo: percepciones (sueldos y salarios).
    pub perceptions_account_id: Uuid,
    /// Cargo: otros pagos (p. ej. subsidio para el empleo). Obligatoria si hay.
    pub other_payments_account_id: Option<Uuid>,
    /// Abono: ISR retenido.
    pub isr_account_id: Option<Uuid>,
    /// Abono: cuota obrera IMSS retenida.
    pub imss_account_id: Option<Uuid>,
    /// Abono: otras deducciones (préstamos, Infonavit, etc.).
    pub other_deductions_account_id: Option<Uuid>,
    /// Abono: neto pagado (banco) o por pagar (acreedores).
    pub net_account_id: Uuid,
}

/// Arma la póliza (borrador) de una nómina con los totales vigentes.
/// Requiere Contabilidad. Cuadra por construcción:
/// percepciones + otros pagos = ISR + IMSS + otras deducciones + neto.
pub async fn generate_entry(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    run_id: Uuid,
    a: EntryAccounts,
) -> Result<Run, PayrollError> {
    require(m, &[Role::Accounting])?;
    let run: Run = sqlx::query_as(&format!("{RUN} WHERE r.id = $1 FOR UPDATE OF r"))
        .bind(run_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(PayrollError::NotFound)?;
    if run.entry_id.is_some() {
        return Err(PayrollError::Conflict("la nómina ya tiene póliza".into()));
    }
    if run.receipt_count == 0 {
        return Err(PayrollError::Invalid(
            "la nómina no tiene recibos vigentes".into(),
        ));
    }
    if run.perceptions + run.other_payments - run.deductions != run.net {
        return Err(PayrollError::Invalid(
            "el neto importado no cuadra con percepciones, otros pagos y deducciones: revisa los recibos con observaciones".into(),
        ));
    }
    if let Some(d) = run.control_difference {
        if !d.is_zero() {
            return Err(PayrollError::Invalid(format!(
                "el neto no cuadra con CONTPAQi (diferencia {d}): falta importar o cancelar recibos"
            )));
        }
    }
    let other_ded = run.deductions - run.isr_withheld - run.imss_withheld;
    let mut lines = Vec::new();
    let mut push = |acct: Option<Uuid>, debit: Decimal, credit: Decimal, what: &str| {
        if debit.is_zero() && credit.is_zero() {
            return Ok(());
        }
        let account_id =
            acct.ok_or_else(|| PayrollError::Invalid(format!("falta la cuenta de {what}")))?;
        lines.push(LineInput {
            account_id,
            debit,
            credit,
            description: Some(what.to_string()),
            project_id: None,
        });
        Ok::<(), PayrollError>(())
    };
    push(
        Some(a.perceptions_account_id),
        run.perceptions,
        Decimal::ZERO,
        "percepciones",
    )?;
    push(
        a.other_payments_account_id,
        run.other_payments,
        Decimal::ZERO,
        "otros pagos",
    )?;
    push(
        a.isr_account_id,
        Decimal::ZERO,
        run.isr_withheld,
        "ISR retenido",
    )?;
    push(
        a.imss_account_id,
        Decimal::ZERO,
        run.imss_withheld,
        "IMSS retenido",
    )?;
    push(
        a.other_deductions_account_id,
        Decimal::ZERO,
        other_ded,
        "otras deducciones",
    )?;
    push(
        Some(a.net_account_id),
        Decimal::ZERO,
        run.net,
        "neto pagado",
    )?;

    // Egreso si el neto sale de una cuenta bancaria; si no, diario.
    let (is_bank,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM mh.bank_accounts WHERE ledger_account_id = $1)",
    )
    .bind(a.net_account_id)
    .fetch_one(&mut **tx)
    .await?;
    let kind = if is_bank { "egreso" } else { "diario" };
    let tipo = if run.payroll_type == "E" {
        "extraordinaria"
    } else {
        "ordinaria"
    };
    let e = entries::create_with_source(
        tx,
        company,
        m,
        EntryInput {
            kind: kind.into(),
            entry_date: run.payment_date,
            concept: format!(
                "Nómina {tipo} del {} al {} (pago {}), {} recibos",
                run.period_start, run.period_end, run.payment_date, run.receipt_count
            ),
            lines,
        },
        "payroll",
    )
    .await?;
    sqlx::query("UPDATE mh.payroll_runs SET entry_id = $2 WHERE id = $1")
        .bind(run_id)
        .bind(e.summary.id)
        .execute(&mut **tx)
        .await?;
    get_run(tx, m, run_id).await
}

// ---------------------------------------------------------------------
// Reparto por obra (alimenta la rentabilidad)
// ---------------------------------------------------------------------

const MAX_SPLITS: usize = 50;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Allocation {
    pub project_id: Uuid,
    pub project_name: String,
    pub amount: Decimal,
}

/// Reparto de un recibo (persona): solo RH/admin.
pub async fn allocations(
    tx: &mut Tx,
    m: &Membership,
    receipt: Uuid,
) -> Result<Vec<Allocation>, PayrollError> {
    require(m, HR_ROLES)?;
    Ok(sqlx::query_as(
        "SELECT a.project_id, p.name AS project_name, a.amount FROM mh.payroll_allocations a \
         JOIN mh.projects p ON p.company_id = a.company_id AND p.id = a.project_id \
         WHERE a.receipt_id = $1 ORDER BY p.name",
    )
    .bind(receipt)
    .fetch_all(&mut **tx)
    .await?)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AmountSplit {
    pub project_id: Uuid,
    pub amount: Decimal,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetAllocations {
    /// Reemplaza todo el reparto del recibo; lista vacía lo quita.
    pub splits: Vec<AmountSplit>,
}

fn check_projects<'a>(ids: impl Iterator<Item = &'a Uuid>) -> Result<(), PayrollError> {
    let mut seen = std::collections::HashSet::new();
    let mut n = 0;
    for id in ids {
        n += 1;
        if !seen.insert(*id) {
            return Err(PayrollError::Invalid("una obra aparece dos veces".into()));
        }
    }
    if n > MAX_SPLITS {
        return Err(PayrollError::Invalid(format!("máximo {MAX_SPLITS} obras")));
    }
    Ok(())
}

async fn receipt_perceptions(tx: &mut Tx, receipt: Uuid) -> Result<Decimal, PayrollError> {
    let r: Option<(Decimal, String)> = sqlx::query_as(
        "SELECT perceptions, status FROM mh.payroll_receipts WHERE id = $1 FOR UPDATE",
    )
    .bind(receipt)
    .fetch_optional(&mut **tx)
    .await?;
    match r {
        None => Err(PayrollError::NotFound),
        Some((_, st)) if st != "active" => Err(PayrollError::Conflict(
            "el recibo está cancelado: no se reparte".into(),
        )),
        Some((p, _)) => Ok(p),
    }
}

async fn replace(
    tx: &mut Tx,
    company: CompanyId,
    receipt: Uuid,
    splits: &[(Uuid, Decimal)],
) -> Result<(), PayrollError> {
    sqlx::query("DELETE FROM mh.payroll_allocations WHERE receipt_id = $1")
        .bind(receipt)
        .execute(&mut **tx)
        .await?;
    for (project, amount) in splits {
        if amount.is_zero() {
            continue;
        }
        sqlx::query(
            "INSERT INTO mh.payroll_allocations (company_id, receipt_id, project_id, amount, allocated_by) \
             VALUES ($1, $2, $3, $4, mh.current_user_id())",
        )
        .bind(company.0)
        .bind(receipt)
        .bind(project)
        .bind(amount)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

pub async fn set_allocations(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    receipt: Uuid,
    b: SetAllocations,
) -> Result<Vec<Allocation>, PayrollError> {
    require(m, HR_ROLES)?;
    check_projects(b.splits.iter().map(|x| &x.project_id))?;
    let mut total = Decimal::ZERO;
    let mut splits = Vec::with_capacity(b.splits.len());
    for x in &b.splits {
        if x.amount <= Decimal::ZERO || x.amount.scale() > 2 {
            return Err(PayrollError::Invalid(
                "cada importe debe ser positivo y con 2 decimales como máximo".into(),
            ));
        }
        total += x.amount;
        splits.push((x.project_id, x.amount));
    }
    let perceptions = receipt_perceptions(tx, receipt).await?;
    if total > perceptions {
        return Err(PayrollError::Invalid(format!(
            "el reparto ({total}) pasa de las percepciones del recibo ({perceptions})"
        )));
    }
    replace(tx, company, receipt, &splits).await?;
    allocations(tx, m, receipt).await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PercentSplit {
    pub project_id: Uuid,
    /// Porcentaje de la percepción de cada recibo (0.01 a 100, 2 decimales).
    pub percent: Decimal,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllocateRun {
    pub splits: Vec<PercentSplit>,
}

/// Reparte cada recibo vigente de la nómina por porcentaje. Si los porcentajes
/// suman 100, el centavo de redondeo va a la última obra y el recibo queda
/// repartido completo. Reemplaza los repartos anteriores de esa nómina.
pub fn split_by_percent(perceptions: Decimal, splits: &[(Uuid, Decimal)]) -> Vec<(Uuid, Decimal)> {
    let hundred = Decimal::from(100);
    let full = splits.iter().map(|x| x.1).sum::<Decimal>() == hundred;
    let mut out = Vec::with_capacity(splits.len());
    let mut used = Decimal::ZERO;
    for (i, (p, pct)) in splits.iter().enumerate() {
        let amount = if full && i + 1 == splits.len() {
            perceptions - used
        } else {
            (perceptions * pct / hundred)
                .round_dp_with_strategy(2, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
        };
        used += amount;
        out.push((*p, amount));
    }
    out
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct RunAllocation {
    pub project_id: Uuid,
    pub project_name: String,
    pub amount: Decimal,
}

#[derive(Debug, Serialize)]
pub struct RunAllocationSummary {
    pub perceptions: Decimal,
    pub allocated: Decimal,
    pub unallocated: Decimal,
    pub projects: Vec<RunAllocation>,
}

/// Totales por obra de una nómina (sin personas). RH y Contabilidad.
pub async fn run_allocations(
    tx: &mut Tx,
    m: &Membership,
    run: Uuid,
) -> Result<RunAllocationSummary, PayrollError> {
    require(m, READ_ROLES)?;
    let (perceptions,): (Decimal,) =
        sqlx::query_as("SELECT perceptions FROM mh.payroll_runs WHERE id = $1")
            .bind(run)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(PayrollError::NotFound)?;
    let projects: Vec<RunAllocation> = sqlx::query_as(
        "SELECT c.project_id, p.name AS project_name, c.amount FROM mh.project_payroll_costs c \
         JOIN mh.projects p ON p.company_id = c.company_id AND p.id = c.project_id \
         WHERE c.run_id = $1 ORDER BY c.amount DESC, p.name",
    )
    .bind(run)
    .fetch_all(&mut **tx)
    .await?;
    let allocated: Decimal = projects.iter().map(|x| x.amount).sum();
    Ok(RunAllocationSummary {
        perceptions,
        allocated,
        unallocated: perceptions - allocated,
        projects,
    })
}

pub async fn allocate_run(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    run: Uuid,
    b: AllocateRun,
) -> Result<RunAllocationSummary, PayrollError> {
    require(m, HR_ROLES)?;
    if b.splits.is_empty() {
        return Err(PayrollError::Invalid("indica al menos una obra".into()));
    }
    check_projects(b.splits.iter().map(|x| &x.project_id))?;
    let mut sum = Decimal::ZERO;
    for x in &b.splits {
        if x.percent <= Decimal::ZERO || x.percent > Decimal::from(100) || x.percent.scale() > 2 {
            return Err(PayrollError::Invalid(
                "cada porcentaje va de 0.01 a 100, con 2 decimales como máximo".into(),
            ));
        }
        sum += x.percent;
    }
    if sum > Decimal::from(100) {
        return Err(PayrollError::Invalid(format!(
            "los porcentajes suman {sum}%, más de 100%"
        )));
    }
    let pct: Vec<(Uuid, Decimal)> = b.splits.iter().map(|x| (x.project_id, x.percent)).collect();
    let receipts: Vec<(Uuid, Decimal)> = sqlx::query_as(
        "SELECT id, perceptions FROM mh.payroll_receipts WHERE run_id = $1 AND status = 'active' \
         ORDER BY id FOR UPDATE",
    )
    .bind(run)
    .fetch_all(&mut **tx)
    .await?;
    if receipts.is_empty() {
        return Err(PayrollError::Conflict(
            "la nómina no tiene recibos vigentes".into(),
        ));
    }
    for (receipt, perceptions) in receipts {
        replace(tx, company, receipt, &split_by_percent(perceptions, &pct)).await?;
    }
    run_allocations(tx, m, run).await
}

#[cfg(test)]
mod split_tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn full_split_assigns_rounding_cent_to_last_project() {
        let (a, b, c) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let s = split_by_percent(
            dec!(100.00),
            &[(a, dec!(33.33)), (b, dec!(33.33)), (c, dec!(33.34))],
        );
        assert_eq!(s.iter().map(|x| x.1).sum::<Decimal>(), dec!(100.00));
        let s = split_by_percent(dec!(1000.01), &[(a, dec!(50)), (b, dec!(50))]);
        assert_eq!(s, vec![(a, dec!(500.01)), (b, dec!(500.00))]);
        // Parcial: no se fuerza el total.
        let s = split_by_percent(dec!(1000), &[(a, dec!(40))]);
        assert_eq!(s, vec![(a, dec!(400.00))]);
    }
}
