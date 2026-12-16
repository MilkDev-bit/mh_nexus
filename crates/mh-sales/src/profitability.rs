//! Rentabilidad por Obra y gastos de obra.
//!
//! Regla de MH: el costo de una obra se forma SOLO con lo registrado en
//! Nexus (compras recibidas, salidas netas de almacén y gastos de obra).
//! Lo comprometido en OC aún no recibidas se reporta aparte como costo
//! proyectado. Ver `migrations/006_profitability.sql`.
//!
//! Ver rentabilidad exige `CAN_VIEW_PROFITABILITY` (o admin) en la razón
//! social ACTIVA: no hay vista consolidada de grupo aquí.

use crate::{require, SalesError};
use chrono::{DateTime, NaiveDate, Utc};
use mh_core::money::serde_amount;
use mh_core::{Permission, Role};
use mh_db::{Membership, Tx};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Quién registra y cancela gastos de obra.
const EXPENSES_WRITE: &[Role] = &[Role::Purchasing, Role::Payments];

pub const CATEGORIES: [&str; 6] = [
    "mano_de_obra",
    "subcontrato",
    "renta_equipo",
    "fletes",
    "viaticos",
    "otros",
];

fn can_view(m: &Membership) -> bool {
    m.has(Permission::ViewProfitability) || m.has_any_role(&[Role::Admin])
}

fn require_view(m: &Membership) -> Result<(), SalesError> {
    if can_view(m) {
        Ok(())
    } else {
        Err(SalesError::Forbidden)
    }
}

#[derive(Debug, sqlx::FromRow)]
struct Row {
    project_id: Uuid,
    name: String,
    stage: String,
    status: String,
    external_obra_id: Option<String>,
    currency_id: String,
    fx_rate: Decimal,
    sales_order_folio: Option<String>,
    contrato_mxn: Decimal,
    presupuesto: Decimal,
    compras: Decimal,
    almacen: Decimal,
    gastos: Decimal,
    costo_real: Decimal,
    comprometido: Decimal,
    oc_otra_moneda: i64,
    facturado: Decimal,
    cobrado: Decimal,
    por_cobrar: Decimal,
}

#[derive(Debug, Serialize)]
pub struct ProjectProfitability {
    pub project_id: Uuid,
    pub name: String,
    pub stage: String,
    pub status: String,
    pub external_obra_id: Option<String>,
    pub currency_id: String,
    pub fx_rate: Decimal,
    pub sales_order_folio: Option<String>,
    pub contrato_mxn: Decimal,
    pub presupuesto: Decimal,
    pub compras: Decimal,
    pub almacen: Decimal,
    pub gastos: Decimal,
    pub costo_real: Decimal,
    pub comprometido: Decimal,
    pub costo_proyectado: Decimal,
    pub margen: Decimal,
    pub margen_pct: Option<Decimal>,
    pub margen_proyectado: Decimal,
    pub margen_proyectado_pct: Option<Decimal>,
    /// Costo real / presupuesto × 100.
    pub ejercido_pct: Option<Decimal>,
    pub oc_otra_moneda: i64,
    /// Facturado timbrado vigente, sin IVA, en MXN.
    pub facturado: Decimal,
    /// Cobrado (parte sin IVA de lo cobrado), en MXN.
    pub cobrado: Decimal,
    /// Saldo por cobrar de facturas timbradas, con IVA, en MXN.
    pub por_cobrar: Decimal,
    /// Contrato − facturado.
    pub por_facturar: Decimal,
    /// Cobrado − costo real: lo que la obra ya devolvió en efectivo.
    pub flujo: Decimal,
    pub alertas: Vec<&'static str>,
}

/// Importe en MXN siempre con 2 decimales en la respuesta ("0.00", no "0").
pub fn m2(d: Decimal) -> Decimal {
    let mut x = d.round_dp_with_strategy(2, rust_decimal::RoundingStrategy::MidpointAwayFromZero);
    x.rescale(2);
    x
}

/// `num / den × 100` a 2 decimales; `None` si no hay base.
pub fn pct(num: Decimal, den: Decimal) -> Option<Decimal> {
    if den <= Decimal::ZERO {
        return None;
    }
    num.checked_mul(Decimal::ONE_HUNDRED)?
        .checked_div(den)
        .map(m2)
}

impl From<Row> for ProjectProfitability {
    fn from(mut r: Row) -> Self {
        for v in [
            &mut r.contrato_mxn,
            &mut r.presupuesto,
            &mut r.compras,
            &mut r.almacen,
            &mut r.gastos,
            &mut r.costo_real,
            &mut r.comprometido,
            &mut r.facturado,
            &mut r.cobrado,
            &mut r.por_cobrar,
        ] {
            *v = m2(*v);
        }
        let costo_proyectado = r.costo_real + r.comprometido;
        let margen = r.contrato_mxn - r.costo_real;
        let margen_proyectado = r.contrato_mxn - costo_proyectado;
        let mut alertas = Vec::new();
        if margen < Decimal::ZERO {
            alertas.push("margen_negativo");
        } else if margen_proyectado < Decimal::ZERO {
            alertas.push("margen_proyectado_negativo");
        }
        if r.presupuesto > Decimal::ZERO && costo_proyectado > r.presupuesto {
            alertas.push("costo_sobre_presupuesto");
        }
        if r.presupuesto.is_zero() {
            alertas.push("sin_presupuesto");
        }
        if r.contrato_mxn.is_zero() {
            alertas.push("sin_contrato");
        }
        if r.oc_otra_moneda > 0 {
            alertas.push("oc_en_otra_moneda_excluida");
        }
        if r.facturado > r.contrato_mxn && !r.contrato_mxn.is_zero() {
            alertas.push("facturado_sobre_contrato");
        }
        Self {
            margen_pct: pct(margen, r.contrato_mxn),
            margen_proyectado_pct: pct(margen_proyectado, r.contrato_mxn),
            ejercido_pct: pct(r.costo_real, r.presupuesto),
            project_id: r.project_id,
            name: r.name,
            stage: r.stage,
            status: r.status,
            external_obra_id: r.external_obra_id,
            currency_id: r.currency_id,
            fx_rate: r.fx_rate,
            sales_order_folio: r.sales_order_folio,
            contrato_mxn: r.contrato_mxn,
            presupuesto: r.presupuesto,
            compras: r.compras,
            almacen: r.almacen,
            gastos: r.gastos,
            costo_real: r.costo_real,
            comprometido: r.comprometido,
            costo_proyectado,
            margen,
            margen_proyectado,
            oc_otra_moneda: r.oc_otra_moneda,
            por_facturar: m2(r.contrato_mxn - r.facturado),
            flujo: m2(r.cobrado - r.costo_real),
            facturado: r.facturado,
            cobrado: r.cobrado,
            por_cobrar: r.por_cobrar,
            alertas,
        }
    }
}

#[derive(Debug, Serialize, Default)]
pub struct Summary {
    pub obras: usize,
    pub contrato_mxn: Decimal,
    pub costo_real: Decimal,
    pub comprometido: Decimal,
    pub margen: Decimal,
    pub margen_pct: Option<Decimal>,
    pub obras_con_margen_negativo: usize,
    pub facturado: Decimal,
    pub cobrado: Decimal,
    pub por_cobrar: Decimal,
}

#[derive(Debug, Serialize)]
pub struct Profitability {
    pub summary: Summary,
    pub projects: Vec<ProjectProfitability>,
}

const ROW_SQL: &str = "SELECT project_id, name, stage, status, external_obra_id, currency_id::text AS currency_id,
        fx_rate::numeric AS fx_rate, sales_order_folio, contrato_mxn, presupuesto, compras, almacen, gastos,
        costo_real, comprometido, oc_otra_moneda, facturado, cobrado, por_cobrar
   FROM mh.project_profitability";

/// Rentabilidad de las obras de la razón social activa (sin canceladas).
pub async fn list(tx: &mut Tx, m: &Membership) -> Result<Profitability, SalesError> {
    require_view(m)?;
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "{ROW_SQL} WHERE status <> 'cancelled' ORDER BY name"
    ))
    .fetch_all(&mut **tx)
    .await?;
    let projects: Vec<ProjectProfitability> = rows.into_iter().map(Into::into).collect();
    let mut s = Summary {
        obras: projects.len(),
        ..Default::default()
    };
    for p in &projects {
        s.contrato_mxn += p.contrato_mxn;
        s.costo_real += p.costo_real;
        s.comprometido += p.comprometido;
        s.margen += p.margen;
        s.facturado += p.facturado;
        s.cobrado += p.cobrado;
        s.por_cobrar += p.por_cobrar;
        if p.margen < Decimal::ZERO {
            s.obras_con_margen_negativo += 1;
        }
    }
    s.margen_pct = pct(s.margen, s.contrato_mxn);
    for v in [
        &mut s.contrato_mxn,
        &mut s.costo_real,
        &mut s.comprometido,
        &mut s.margen,
        &mut s.facturado,
        &mut s.cobrado,
        &mut s.por_cobrar,
    ] {
        *v = m2(*v);
    }
    Ok(Profitability {
        summary: s,
        projects,
    })
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Bucket {
    pub bucket: String,
    pub monto: Decimal,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Month {
    /// `YYYY-MM`
    pub mes: String,
    pub compras: Decimal,
    pub almacen: Decimal,
    pub gastos: Decimal,
    pub acumulado: Decimal,
}

#[derive(Debug, Serialize)]
pub struct ProjectDetail {
    #[serde(flatten)]
    pub project: ProjectProfitability,
    pub por_categoria: Vec<Bucket>,
    pub por_mes: Vec<Month>,
}

pub async fn detail(
    tx: &mut Tx,
    m: &Membership,
    project: Uuid,
) -> Result<ProjectDetail, SalesError> {
    require_view(m)?;
    let row: Row = sqlx::query_as(&format!("{ROW_SQL} WHERE project_id = $1"))
        .bind(project)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(SalesError::NotFound)?;
    let por_categoria: Vec<Bucket> = sqlx::query_as(
        "SELECT bucket, round(sum(amount), 2) AS monto FROM mh.project_cost_events
          WHERE project_id = $1 GROUP BY bucket HAVING sum(amount) <> 0 ORDER BY 2 DESC",
    )
    .bind(project)
    .fetch_all(&mut **tx)
    .await?;
    let por_mes: Vec<Month> = sqlx::query_as(
        "SELECT to_char(date_trunc('month', on_date), 'YYYY-MM') AS mes,
                round(coalesce(sum(amount) FILTER (WHERE bucket = 'compras'), 0), 2) AS compras,
                round(coalesce(sum(amount) FILTER (WHERE bucket = 'almacen'), 0), 2) AS almacen,
                round(coalesce(sum(amount) FILTER (WHERE bucket NOT IN ('compras', 'almacen')), 0), 2) AS gastos,
                round(sum(sum(amount)) OVER (ORDER BY date_trunc('month', on_date)), 2) AS acumulado
           FROM mh.project_cost_events WHERE project_id = $1
          GROUP BY date_trunc('month', on_date) ORDER BY 1",
    )
    .bind(project)
    .fetch_all(&mut **tx)
    .await?;
    Ok(ProjectDetail {
        project: row.into(),
        por_categoria,
        por_mes,
    })
}

// ---------------------------------------------------------------------
// Gastos de obra
// ---------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewExpense {
    pub category: String,
    pub description: String,
    #[serde(default)]
    pub supplier_id: Option<Uuid>,
    #[serde(default)]
    pub reference: Option<String>,
    pub expense_date: NaiveDate,
    #[serde(deserialize_with = "serde_amount::deserialize")]
    pub amount: Decimal,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Expense {
    pub id: Uuid,
    pub project_id: Uuid,
    pub category: String,
    pub description: String,
    pub supplier_id: Option<Uuid>,
    pub supplier_name: Option<String>,
    pub reference: Option<String>,
    pub expense_date: NaiveDate,
    pub amount: Decimal,
    pub created_at: DateTime<Utc>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub row_version: i64,
}

const EXPENSE_SQL: &str = "SELECT e.id, e.project_id, e.category, e.description, e.supplier_id,
        s.legal_name AS supplier_name, e.reference, e.expense_date, e.amount::numeric AS amount,
        e.created_at, e.cancelled_at, e.cancel_reason, e.row_version
   FROM mh.project_expenses e
   LEFT JOIN mh.parties s ON s.company_id = e.company_id AND s.id = e.supplier_id";

fn require_expense_read(m: &Membership) -> Result<(), SalesError> {
    if can_view(m) || m.has_any_role(EXPENSES_WRITE) {
        Ok(())
    } else {
        Err(SalesError::Forbidden)
    }
}

pub async fn list_expenses(
    tx: &mut Tx,
    m: &Membership,
    project: Uuid,
) -> Result<Vec<Expense>, SalesError> {
    require_expense_read(m)?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM mh.projects WHERE id = $1)")
            .bind(project)
            .fetch_one(&mut **tx)
            .await?;
    if !exists {
        return Err(SalesError::NotFound);
    }
    Ok(sqlx::query_as(&format!(
        "{EXPENSE_SQL} WHERE e.project_id = $1 ORDER BY e.expense_date DESC, e.created_at DESC"
    ))
    .bind(project)
    .fetch_all(&mut **tx)
    .await?)
}

pub async fn create_expense(
    tx: &mut Tx,
    m: &Membership,
    project: Uuid,
    e: NewExpense,
) -> Result<Expense, SalesError> {
    require(m, EXPENSES_WRITE)?;
    if !CATEGORIES.contains(&e.category.as_str()) {
        return Err(SalesError::Invalid("categoria_desconocida".into()));
    }
    if e.amount <= Decimal::ZERO {
        return Err(SalesError::Invalid("el_importe_debe_ser_positivo".into()));
    }
    if e.description.trim().is_empty() {
        return Err(SalesError::Invalid("descripcion_requerida".into()));
    }
    let status: Option<String> = sqlx::query_scalar("SELECT status FROM mh.projects WHERE id = $1")
        .bind(project)
        .fetch_optional(&mut **tx)
        .await?;
    match status.as_deref() {
        None => return Err(SalesError::NotFound),
        Some("cancelled") | Some("closed") => {
            return Err(SalesError::Conflict("la_obra_no_admite_gastos".into()))
        }
        _ => {}
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO mh.project_expenses (company_id, project_id, category, description, supplier_id, reference, expense_date, amount)
         VALUES (mh.current_company_id(), $1, $2, $3, $4, $5, $6, $7) RETURNING id",
    )
    .bind(project)
    .bind(&e.category)
    .bind(e.description.trim())
    .bind(e.supplier_id)
    .bind(e.reference.as_deref().map(str::trim).filter(|r| !r.is_empty()))
    .bind(e.expense_date)
    .bind(e.amount)
    .fetch_one(&mut **tx)
    .await?;
    fetch_expense(tx, id).await
}

async fn fetch_expense(tx: &mut Tx, id: Uuid) -> Result<Expense, SalesError> {
    sqlx::query_as(&format!("{EXPENSE_SQL} WHERE e.id = $1"))
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(SalesError::NotFound)
}

pub async fn cancel_expense(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
    row_version: i64,
    reason: &str,
) -> Result<Expense, SalesError> {
    require(m, EXPENSES_WRITE)?;
    let reason = reason.trim();
    if reason.is_empty() || reason.len() > 500 {
        return Err(SalesError::Invalid("motivo_requerido".into()));
    }
    let n = sqlx::query(
        "UPDATE mh.project_expenses SET cancelled_at = now(), cancel_reason = $3
          WHERE id = $1 AND row_version = $2 AND cancelled_at IS NULL",
    )
    .bind(id)
    .bind(row_version)
    .bind(reason)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if n == 0 {
        let e = fetch_expense(tx, id).await?;
        return Err(SalesError::Conflict(if e.cancelled_at.is_some() {
            "el_gasto_ya_esta_cancelado".into()
        } else {
            "version_desactualizada".into()
        }));
    }
    fetch_expense(tx, id).await
}

#[cfg(test)]
mod tests {
    use super::pct;
    use rust_decimal_macros::dec;

    #[test]
    fn percentages_are_exact_and_safe() {
        assert_eq!(pct(dec!(1), dec!(3)), Some(dec!(33.33)));
        assert_eq!(pct(dec!(2), dec!(3)), Some(dec!(66.67)));
        assert_eq!(pct(dec!(-50), dec!(200)), Some(dec!(-25.00)));
        assert_eq!(pct(dec!(5), dec!(0)), None);
        assert_eq!(super::m2(dec!(0)).to_string(), "0.00");
        assert_eq!(super::m2(dec!(2.005)).to_string(), "2.01");
    }
}
