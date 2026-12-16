//! Cotizaciones y Órdenes de Venta.
//!
//! Flujo: `quotation` → `quotation_sent` → `sale_order`; `cancelled` desde
//! cualquiera; `cancelled` → `quotation`. La base de datos valida las
//! transiciones y recalcula totales; aquí se validan permisos y entradas.

use crate::{require, rich_text, SalesError};
use chrono::{DateTime, Utc};
use mh_core::money::serde_amount;
use mh_core::Role;
use mh_db::{Membership, Tx};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const WRITE: &[Role] = &[Role::Sales];
const READ: &[Role] = &[Role::Sales, Role::Billing, Role::Operations];
const MAX_LINES: usize = 500;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewLine {
    #[serde(default)]
    pub sequence: Option<i32>,
    #[serde(default)]
    pub product_id: Option<Uuid>,
    pub description: String,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(deserialize_with = "serde_amount::deserialize")]
    pub quantity: Decimal,
    #[serde(deserialize_with = "serde_amount::deserialize")]
    pub unit_price: Decimal,
    #[serde(default, deserialize_with = "serde_amount::option::deserialize")]
    pub tax_rate: Option<Decimal>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewQuotation {
    pub customer_id: Uuid,
    pub nombre_proyecto_obra: String,
    #[serde(default)]
    pub folio_oc_cliente: Option<String>,
    #[serde(default)]
    pub currency_id: Option<String>,
    #[serde(default)]
    pub terms_doc: Option<serde_json::Value>,
    #[serde(default)]
    pub lines: Vec<NewLine>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct OrderSummary {
    pub id: Uuid,
    pub folio: String,
    pub status: String,
    pub customer_id: Uuid,
    pub customer_name: String,
    pub nombre_proyecto_obra: String,
    pub folio_oc_cliente: Option<String>,
    pub currency_id: String,
    pub amount_untaxed: Decimal,
    pub amount_tax: Decimal,
    pub amount_total: Decimal,
    pub row_version: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct OrderLine {
    pub id: Uuid,
    pub sequence: i32,
    pub product_id: Option<Uuid>,
    pub description: String,
    pub unit: String,
    pub quantity: Decimal,
    pub unit_price: Decimal,
    pub tax_rate: Decimal,
    pub subtotal: Decimal,
    pub row_version: i64,
}

#[derive(Debug, Serialize)]
pub struct Order {
    #[serde(flatten)]
    pub summary: OrderSummary,
    pub terms_doc: Option<serde_json::Value>,
    pub lines: Vec<OrderLine>,
}

const SUMMARY_SQL: &str =
    "SELECT o.id, o.folio, o.status, o.customer_id, c.legal_name AS customer_name,
        o.nombre_proyecto_obra, o.folio_oc_cliente, o.currency_id::text AS currency_id,
        o.amount_untaxed::numeric AS amount_untaxed, o.amount_tax::numeric AS amount_tax,
        o.amount_total::numeric AS amount_total, o.row_version, o.created_at
   FROM mh.sales_orders o
   JOIN mh.parties c ON c.company_id = o.company_id AND c.id = o.customer_id";

fn validate_line(l: &NewLine) -> Result<(), SalesError> {
    if l.description.trim().is_empty() {
        return Err(SalesError::Invalid("descripcion_vacia".into()));
    }
    if l.quantity <= Decimal::ZERO || l.unit_price < Decimal::ZERO {
        return Err(SalesError::Invalid("cantidad_o_precio_invalido".into()));
    }
    Ok(())
}

async fn insert_line(tx: &mut Tx, order: Uuid, seq: i32, l: &NewLine) -> Result<(), SalesError> {
    validate_line(l)?;
    sqlx::query(
        "INSERT INTO mh.sales_order_lines
           (company_id, order_id, sequence, product_id, description, unit, quantity, unit_price, tax_rate)
         VALUES (mh.current_company_id(), $1, $2, $3, $4, coalesce($5, 'servicio'), $6, $7, coalesce($8, 0.16))",
    )
    .bind(order)
    .bind(l.sequence.unwrap_or(seq))
    .bind(l.product_id)
    .bind(l.description.trim())
    .bind(l.unit.as_deref())
    .bind(l.quantity)
    .bind(l.unit_price)
    .bind(l.tax_rate)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn create_quotation(
    tx: &mut Tx,
    m: &Membership,
    q: NewQuotation,
) -> Result<Order, SalesError> {
    require(m, WRITE)?;
    if q.nombre_proyecto_obra.trim().is_empty() {
        return Err(SalesError::Invalid("nombre_proyecto_obra vacío".into()));
    }
    if q.lines.len() > MAX_LINES {
        return Err(SalesError::Invalid("demasiadas partidas".into()));
    }
    if let Some(doc) = &q.terms_doc {
        rich_text::validate(doc).map_err(SalesError::Invalid)?;
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO mh.sales_orders
           (company_id, customer_id, nombre_proyecto_obra, folio_oc_cliente, currency_id, terms_doc)
         SELECT mh.current_company_id(), $1, $2, $3, coalesce($4, 'MXN'), $5
         WHERE EXISTS (SELECT 1 FROM mh.parties p WHERE p.id = $1 AND p.is_customer)
         RETURNING id",
    )
    .bind(q.customer_id)
    .bind(q.nombre_proyecto_obra.trim())
    .bind(q.folio_oc_cliente)
    .bind(q.currency_id)
    .bind(q.terms_doc)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| SalesError::Invalid("cliente_invalido".into()))?;
    for (i, l) in q.lines.iter().enumerate() {
        let seq = i32::try_from((i + 1) * 10).unwrap_or(i32::MAX);
        insert_line(tx, id, seq, l).await?;
    }
    get_order(tx, m, id).await
}

pub async fn list_orders(
    tx: &mut Tx,
    m: &Membership,
    status: Option<&str>,
) -> Result<Vec<OrderSummary>, SalesError> {
    require(m, READ)?;
    let sql =
        format!("{SUMMARY_SQL} WHERE ($1::text IS NULL OR o.status = $1) ORDER BY o.folio DESC");
    Ok(sqlx::query_as::<_, OrderSummary>(&sql)
        .bind(status)
        .fetch_all(&mut **tx)
        .await?)
}

pub async fn get_order(tx: &mut Tx, m: &Membership, id: Uuid) -> Result<Order, SalesError> {
    require(m, READ)?;
    let sql = format!("{SUMMARY_SQL} WHERE o.id = $1");
    let summary = sqlx::query_as::<_, OrderSummary>(&sql)
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(SalesError::NotFound)?;
    let terms_doc: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT terms_doc FROM mh.sales_orders WHERE id = $1")
            .bind(id)
            .fetch_one(&mut **tx)
            .await?;
    let lines = sqlx::query_as::<_, OrderLine>(
        "SELECT id, sequence, product_id, description, unit, quantity::numeric AS quantity,
                unit_price::numeric AS unit_price, tax_rate, subtotal, row_version
         FROM mh.sales_order_lines WHERE order_id = $1 ORDER BY sequence, id",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(Order {
        summary,
        terms_doc,
        lines,
    })
}

/// Acción sobre el estado de una orden.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Send,
    Confirm,
    Cancel,
    Reopen,
}

impl Action {
    fn target(self) -> &'static str {
        match self {
            Self::Send => "quotation_sent",
            Self::Confirm => "sale_order",
            Self::Cancel => "cancelled",
            Self::Reopen => "quotation",
        }
    }
}

/// Cambia el estado con concurrencia optimista: `expected_version` debe
/// coincidir con `row_version` actual o se responde conflicto.
pub async fn transition(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
    action: Action,
    expected_version: i64,
) -> Result<Order, SalesError> {
    require(m, WRITE)?;
    let current: Option<String> =
        sqlx::query_scalar("SELECT status FROM mh.sales_orders WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    match current.as_deref() {
        None => return Err(SalesError::NotFound),
        Some(s) if s == action.target() => {
            return Err(SalesError::Conflict(format!(
                "la orden ya está en estado {s}"
            )))
        }
        _ => {}
    }
    let updated =
        sqlx::query("UPDATE mh.sales_orders SET status = $2 WHERE id = $1 AND row_version = $3")
            .bind(id)
            .bind(action.target())
            .bind(expected_version)
            .execute(&mut **tx)
            .await?
            .rows_affected();
    if updated == 0 {
        return Err(stale_or_missing(tx, "mh.sales_orders", id).await);
    }
    get_order(tx, m, id).await
}

pub async fn add_line(
    tx: &mut Tx,
    m: &Membership,
    order: Uuid,
    l: NewLine,
) -> Result<Order, SalesError> {
    require(m, WRITE)?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM mh.sales_orders WHERE id = $1)")
            .bind(order)
            .fetch_one(&mut **tx)
            .await?;
    if !exists {
        return Err(SalesError::NotFound);
    }
    let next: i32 = sqlx::query_scalar(
        "SELECT coalesce(max(sequence), 0) + 10 FROM mh.sales_order_lines WHERE order_id = $1",
    )
    .bind(order)
    .fetch_one(&mut **tx)
    .await?;
    insert_line(tx, order, next, &l).await?;
    get_order(tx, m, order).await
}

pub async fn delete_line(
    tx: &mut Tx,
    m: &Membership,
    order: Uuid,
    line: Uuid,
) -> Result<Order, SalesError> {
    require(m, WRITE)?;
    let n = sqlx::query("DELETE FROM mh.sales_order_lines WHERE order_id = $1 AND id = $2")
        .bind(order)
        .bind(line)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(SalesError::NotFound);
    }
    get_order(tx, m, order).await
}

/// 404 si la fila no es visible (no existe o es de otra empresa);
/// 409 si existe pero cambió de versión.
pub(crate) async fn stale_or_missing(tx: &mut Tx, table: &'static str, id: Uuid) -> SalesError {
    let sql = format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE id = $1)");
    match sqlx::query_scalar::<_, bool>(&sql)
        .bind(id)
        .fetch_one(&mut **tx)
        .await
    {
        Ok(true) => SalesError::Conflict("version_desactualizada".into()),
        Ok(false) => SalesError::NotFound,
        Err(e) => e.into(),
    }
}
