//! Obras ligadas a Cotización/OV y pestaña Explosión de Insumos.
//!
//! Visibilidad de costos: `unit_cost` y `subtotal` solo se devuelven a
//! Compras, Admin o a quien tenga `CAN_VIEW_PROFITABILITY` en la empresa
//! activa. Operaciones edita cantidades; Compras edita costos.

use crate::orders::stale_or_missing;
use crate::{require, SalesError};
use mh_core::money::serde_amount;
use mh_core::{Permission, Role};
use mh_db::{Membership, Tx};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const STAGES: &[&str] = &[
    "mh",
    "wm_activas",
    "terminadas_mh",
    "terminadas_walmart",
    "cancelados",
];

fn can_see_costs(m: &Membership) -> bool {
    m.has_any_role(&[Role::Purchasing]) || m.has(Permission::ViewProfitability)
}

fn can_edit_costs(m: &Membership) -> bool {
    m.has_any_role(&[Role::Purchasing])
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewProject {
    pub name: String,
    pub sales_order_id: Uuid,
    #[serde(default)]
    pub external_obra_id: Option<String>,
    #[serde(default)]
    pub stage: Option<String>,
    /// Obligatorios si la OV está en USD (tipo de cambio histórico).
    #[serde(default, deserialize_with = "serde_amount::option::deserialize")]
    pub fx_rate: Option<Decimal>,
    #[serde(default)]
    pub fx_date: Option<chrono::NaiveDate>,
    #[serde(default)]
    pub fx_source: Option<String>,
}

pub async fn create_project(
    tx: &mut Tx,
    m: &Membership,
    p: NewProject,
) -> Result<Uuid, SalesError> {
    require(m, &[Role::Operations, Role::Sales])?;
    if p.name.trim().is_empty() {
        return Err(SalesError::Invalid("nombre vacío".into()));
    }
    let stage = p.stage.as_deref().unwrap_or("mh");
    if !STAGES.contains(&stage) {
        return Err(SalesError::Invalid("etapa_invalida".into()));
    }
    // El monto contratado y la moneda se toman de la OV (misma empresa por RLS + FK).
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO mh.projects (company_id, name, sales_order_id, external_obra_id, stage,
                                  contract_amount, currency_id, fx_rate, fx_date, fx_source)
         SELECT mh.current_company_id(), $1, s.id, $3, $4, s.amount_untaxed, s.currency_id,
                CASE WHEN s.currency_id = 'MXN' THEN 1 ELSE $5 END,
                CASE WHEN s.currency_id = 'MXN' THEN NULL ELSE $6 END,
                CASE WHEN s.currency_id = 'MXN' THEN NULL ELSE $7 END
         FROM mh.sales_orders s WHERE s.id = $2 AND s.status <> 'cancelled'
         RETURNING id",
    )
    .bind(p.name.trim())
    .bind(p.sales_order_id)
    .bind(p.external_obra_id)
    .bind(stage)
    .bind(p.fx_rate)
    .bind(p.fx_date)
    .bind(p.fx_source)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| SalesError::Invalid("orden_de_venta_invalida".into()))?;
    Ok(id)
}

/// Mover tarjeta en el Kanban.
pub async fn move_stage(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
    stage: &str,
    expected_version: i64,
) -> Result<i64, SalesError> {
    require(m, &[Role::Operations])?;
    if !STAGES.contains(&stage) {
        return Err(SalesError::Invalid("etapa_invalida".into()));
    }
    let v: Option<i64> = sqlx::query_scalar(
        "UPDATE mh.projects SET stage = $2 WHERE id = $1 AND row_version = $3 RETURNING row_version",
    )
    .bind(id)
    .bind(stage)
    .bind(expected_version)
    .fetch_optional(&mut **tx)
    .await?;
    match v {
        Some(v) => Ok(v),
        None => Err(stale_or_missing(tx, "mh.projects", id).await),
    }
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct BudgetLine {
    pub id: Uuid,
    pub sequence: i32,
    pub product_id: Option<Uuid>,
    pub description: String,
    pub unit: String,
    pub quantity: Decimal,
    /// `None` si el usuario no puede ver costos.
    pub unit_cost: Option<Decimal>,
    pub subtotal: Option<Decimal>,
    pub row_version: i64,
}

#[derive(Debug, Serialize)]
pub struct Explosion {
    pub project_id: Uuid,
    pub costs_visible: bool,
    pub lines: Vec<BudgetLine>,
    /// Presupuestado total (`None` si no puede ver costos).
    pub presupuestado: Option<Decimal>,
}

pub async fn explosion(
    tx: &mut Tx,
    m: &Membership,
    project: Uuid,
) -> Result<Explosion, SalesError> {
    require(m, &[Role::Operations, Role::Purchasing, Role::Sales])?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM mh.projects WHERE id = $1)")
            .bind(project)
            .fetch_one(&mut **tx)
            .await?;
    if !exists {
        return Err(SalesError::NotFound);
    }
    let costs = can_see_costs(m);
    // El enmascarado ocurre en SQL: el costo no sale de la base si no procede.
    let lines = sqlx::query_as::<_, BudgetLine>(
        "SELECT id, sequence, product_id, description, unit, quantity::numeric AS quantity,
                CASE WHEN $2 THEN unit_cost::numeric END AS unit_cost,
                CASE WHEN $2 THEN subtotal END AS subtotal, row_version
         FROM mh.project_budget_lines WHERE project_id = $1 ORDER BY sequence, id",
    )
    .bind(project)
    .bind(costs)
    .fetch_all(&mut **tx)
    .await?;
    let presupuestado = costs.then(|| lines.iter().filter_map(|l| l.subtotal).sum());
    Ok(Explosion {
        project_id: project,
        costs_visible: costs,
        lines,
        presupuestado,
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewBudgetLine {
    #[serde(default)]
    pub sequence: Option<i32>,
    #[serde(default)]
    pub product_id: Option<Uuid>,
    pub description: String,
    pub unit: String,
    #[serde(deserialize_with = "serde_amount::deserialize")]
    pub quantity: Decimal,
    #[serde(default, deserialize_with = "serde_amount::option::deserialize")]
    pub unit_cost: Option<Decimal>,
}

pub async fn add_budget_line(
    tx: &mut Tx,
    m: &Membership,
    project: Uuid,
    l: NewBudgetLine,
) -> Result<Uuid, SalesError> {
    require(m, &[Role::Operations, Role::Purchasing])?;
    if l.unit_cost.is_some() && !can_edit_costs(m) {
        return Err(SalesError::Forbidden);
    }
    if l.quantity < Decimal::ZERO || l.unit_cost.is_some_and(|c| c < Decimal::ZERO) {
        return Err(SalesError::Invalid("valores_negativos".into()));
    }
    if l.description.trim().is_empty() || l.unit.trim().is_empty() {
        return Err(SalesError::Invalid("descripcion_o_unidad_vacia".into()));
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO mh.project_budget_lines
           (company_id, project_id, sequence, product_id, description, unit, quantity, unit_cost)
         SELECT mh.current_company_id(), p.id,
                coalesce($2, (SELECT coalesce(max(sequence), 0) + 10 FROM mh.project_budget_lines b WHERE b.project_id = p.id)),
                $3, $4, $5, $6, coalesce($7, 0)
         FROM mh.projects p WHERE p.id = $1
         RETURNING id",
    )
    .bind(project)
    .bind(l.sequence)
    .bind(l.product_id)
    .bind(l.description.trim())
    .bind(l.unit.trim())
    .bind(l.quantity)
    .bind(l.unit_cost)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(SalesError::NotFound)?;
    Ok(id)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetLinePatch {
    pub row_version: i64,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "serde_amount::option::deserialize")]
    pub quantity: Option<Decimal>,
    #[serde(default, deserialize_with = "serde_amount::option::deserialize")]
    pub unit_cost: Option<Decimal>,
    #[serde(default)]
    pub sequence: Option<i32>,
}

pub async fn update_budget_line(
    tx: &mut Tx,
    m: &Membership,
    project: Uuid,
    line: Uuid,
    p: BudgetLinePatch,
) -> Result<i64, SalesError> {
    require(m, &[Role::Operations, Role::Purchasing])?;
    if p.unit_cost.is_some() && !can_edit_costs(m) {
        return Err(SalesError::Forbidden);
    }
    if p.quantity.is_some_and(|q| q < Decimal::ZERO)
        || p.unit_cost.is_some_and(|c| c < Decimal::ZERO)
    {
        return Err(SalesError::Invalid("valores_negativos".into()));
    }
    let v: Option<i64> = sqlx::query_scalar(
        "UPDATE mh.project_budget_lines SET
           description = coalesce($4, description),
           quantity    = coalesce($5, quantity),
           unit_cost   = coalesce($6, unit_cost),
           sequence    = coalesce($7, sequence)
         WHERE project_id = $1 AND id = $2 AND row_version = $3
         RETURNING row_version",
    )
    .bind(project)
    .bind(line)
    .bind(p.row_version)
    .bind(p.description.as_deref().map(str::trim))
    .bind(p.quantity)
    .bind(p.unit_cost)
    .bind(p.sequence)
    .fetch_optional(&mut **tx)
    .await?;
    match v {
        Some(v) => Ok(v),
        None => Err(stale_or_missing(tx, "mh.project_budget_lines", line).await),
    }
}

pub async fn delete_budget_line(
    tx: &mut Tx,
    m: &Membership,
    project: Uuid,
    line: Uuid,
    expected_version: i64,
) -> Result<(), SalesError> {
    require(m, &[Role::Operations, Role::Purchasing])?;
    let n = sqlx::query(
        "DELETE FROM mh.project_budget_lines WHERE project_id = $1 AND id = $2 AND row_version = $3",
    )
    .bind(project)
    .bind(line)
    .bind(expected_version)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(stale_or_missing(tx, "mh.project_budget_lines", line).await);
    }
    Ok(())
}
