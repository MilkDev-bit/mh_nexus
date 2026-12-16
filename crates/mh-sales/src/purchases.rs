//! Compras: requisición (OC en borrador), aprobación por otra persona,
//! recepción, movimientos de almacén, XML CFDI de proveedor y ejecución de
//! la Explosión de Insumos.

use crate::orders::stale_or_missing;
use crate::{cfdi_xml, require, SalesError};
use chrono::{DateTime, Utc};
use mh_core::money::serde_amount;
use mh_core::{Permission, Role};
use mh_db::{Membership, Tx};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const BUY: &[Role] = &[Role::Purchasing];
const READ_PO: &[Role] = &[Role::Purchasing, Role::Payments, Role::Billing];
const MAX_LINES: usize = 500;
/// Tolerancia de conciliación XML vs. OC recibida (redondeos de proveedor).
const TOLERANCE: Decimal = Decimal::from_parts(100, 0, 0, false, 2); // 1.00

fn can_see_costs(m: &Membership) -> bool {
    m.has_any_role(&[Role::Purchasing]) || m.has(Permission::ViewProfitability)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPoLine {
    #[serde(default)]
    pub budget_line_id: Option<Uuid>,
    #[serde(default)]
    pub product_id: Option<Uuid>,
    pub description: String,
    pub unit: String,
    #[serde(deserialize_with = "serde_amount::deserialize")]
    pub quantity: Decimal,
    #[serde(deserialize_with = "serde_amount::deserialize")]
    pub unit_cost: Decimal,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPurchaseOrder {
    pub supplier_id: Uuid,
    /// `None` = compra para almacén general.
    #[serde(default)]
    pub project_id: Option<Uuid>,
    #[serde(default)]
    pub notes: Option<String>,
    pub lines: Vec<NewPoLine>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PoSummary {
    pub id: Uuid,
    pub folio: String,
    pub status: String,
    pub supplier_id: Uuid,
    pub supplier_name: String,
    pub project_id: Option<Uuid>,
    pub project_name: Option<String>,
    pub currency_id: String,
    pub amount_untaxed: Decimal,
    pub created_by: Option<Uuid>,
    pub approved_by: Option<Uuid>,
    pub row_version: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PoLine {
    pub id: Uuid,
    pub sequence: i32,
    pub budget_line_id: Option<Uuid>,
    pub description: String,
    pub unit: String,
    pub quantity: Decimal,
    pub quantity_received: Decimal,
    pub unit_cost: Decimal,
    pub subtotal: Decimal,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SupplierInvoice {
    pub id: Uuid,
    pub sat_uuid: Uuid,
    pub issuer_rfc: String,
    pub subtotal: Decimal,
    pub total: Decimal,
    pub match_status: String,
    pub match_detail: serde_json::Value,
    pub sat_status: String,
}

#[derive(Debug, Serialize)]
pub struct PurchaseOrder {
    #[serde(flatten)]
    pub summary: PoSummary,
    pub lines: Vec<PoLine>,
    pub invoices: Vec<SupplierInvoice>,
}

const PO_SQL: &str = "SELECT o.id, o.folio, o.status, o.supplier_id, s.legal_name AS supplier_name,
        o.project_id, p.name AS project_name, o.currency_id::text AS currency_id,
        o.amount_untaxed::numeric AS amount_untaxed, o.created_by, o.approved_by, o.row_version, o.created_at
   FROM mh.purchase_orders o
   JOIN mh.parties s ON s.company_id = o.company_id AND s.id = o.supplier_id
   LEFT JOIN mh.projects p ON p.company_id = o.company_id AND p.id = o.project_id";

fn check_line(l: &NewPoLine) -> Result<(), SalesError> {
    if l.description.trim().is_empty() || l.unit.trim().is_empty() {
        return Err(SalesError::Invalid("descripcion_o_unidad_vacia".into()));
    }
    if l.quantity <= Decimal::ZERO || l.unit_cost < Decimal::ZERO {
        return Err(SalesError::Invalid("cantidad_o_costo_invalido".into()));
    }
    Ok(())
}

async fn insert_po(tx: &mut Tx, po: &NewPurchaseOrder) -> Result<Uuid, SalesError> {
    if po.lines.is_empty() || po.lines.len() > MAX_LINES {
        return Err(SalesError::Invalid(
            "la OC necesita entre 1 y 500 partidas".into(),
        ));
    }
    for l in &po.lines {
        check_line(l)?;
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO mh.purchase_orders (company_id, supplier_id, project_id, notes)
         VALUES (mh.current_company_id(), $1, $2, $3) RETURNING id",
    )
    .bind(po.supplier_id)
    .bind(po.project_id)
    .bind(po.notes.as_deref())
    .fetch_one(&mut **tx)
    .await?;
    for (i, l) in po.lines.iter().enumerate() {
        sqlx::query(
            "INSERT INTO mh.purchase_order_lines
               (company_id, order_id, sequence, budget_line_id, product_id, description, unit, quantity, unit_cost)
             VALUES (mh.current_company_id(), $1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(id)
        .bind(i32::try_from((i + 1) * 10).unwrap_or(i32::MAX))
        .bind(l.budget_line_id)
        .bind(l.product_id)
        .bind(l.description.trim())
        .bind(l.unit.trim())
        .bind(l.quantity)
        .bind(l.unit_cost)
        .execute(&mut **tx)
        .await?;
    }
    Ok(id)
}

pub async fn create_purchase_order(
    tx: &mut Tx,
    m: &Membership,
    po: NewPurchaseOrder,
) -> Result<PurchaseOrder, SalesError> {
    require(m, BUY)?;
    let id = insert_po(tx, &po).await?;
    get_purchase_order(tx, m, id).await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FromShortages {
    pub supplier_id: Uuid,
    /// Partidas a surtir; vacío = todas las que tengan pendiente > 0.
    #[serde(default)]
    pub budget_line_ids: Vec<Uuid>,
}

/// Requisición desde faltantes de la Explosión: una partida por cada línea
/// con pendiente por ejercer > 0, al costo presupuestado.
pub async fn requisition_from_shortages(
    tx: &mut Tx,
    m: &Membership,
    project_id: Uuid,
    req: FromShortages,
) -> Result<PurchaseOrder, SalesError> {
    require(m, BUY)?;
    let rows: Vec<(Uuid, String, String, Decimal, Decimal)> = sqlx::query_as(
        "SELECT budget_line_id, description, unit, pending_qty, budget_unit_cost::numeric
         FROM mh.budget_execution
         WHERE project_id = $1 AND pending_qty > 0
           AND (cardinality($2::uuid[]) = 0 OR budget_line_id = ANY($2))
         ORDER BY sequence",
    )
    .bind(project_id)
    .bind(&req.budget_line_ids)
    .fetch_all(&mut **tx)
    .await?;
    if rows.is_empty() {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM mh.projects WHERE id = $1)")
                .bind(project_id)
                .fetch_one(&mut **tx)
                .await?;
        return Err(if exists {
            SalesError::Invalid("sin_faltantes".into())
        } else {
            SalesError::NotFound
        });
    }
    let po = NewPurchaseOrder {
        supplier_id: req.supplier_id,
        project_id: Some(project_id),
        notes: Some("Requisición generada desde faltantes de Explosión de Insumos".into()),
        lines: rows
            .into_iter()
            .map(|(id, description, unit, quantity, unit_cost)| NewPoLine {
                budget_line_id: Some(id),
                product_id: None,
                description,
                unit,
                quantity,
                unit_cost,
            })
            .collect(),
    };
    let id = insert_po(tx, &po).await?;
    get_purchase_order(tx, m, id).await
}

pub async fn list_purchase_orders(
    tx: &mut Tx,
    m: &Membership,
    project: Option<Uuid>,
) -> Result<Vec<PoSummary>, SalesError> {
    require(m, READ_PO)?;
    let sql =
        format!("{PO_SQL} WHERE ($1::uuid IS NULL OR o.project_id = $1) ORDER BY o.folio DESC");
    Ok(sqlx::query_as::<_, PoSummary>(&sql)
        .bind(project)
        .fetch_all(&mut **tx)
        .await?)
}

pub async fn get_purchase_order(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
) -> Result<PurchaseOrder, SalesError> {
    require(m, READ_PO)?;
    let sql = format!("{PO_SQL} WHERE o.id = $1");
    let summary = sqlx::query_as::<_, PoSummary>(&sql)
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(SalesError::NotFound)?;
    let lines = sqlx::query_as::<_, PoLine>(
        "SELECT id, sequence, budget_line_id, description, unit, quantity::numeric AS quantity,
                quantity_received::numeric AS quantity_received, unit_cost::numeric AS unit_cost, subtotal
         FROM mh.purchase_order_lines WHERE order_id = $1 ORDER BY sequence, id",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    let invoices = sqlx::query_as::<_, SupplierInvoice>(
        "SELECT id, sat_uuid, issuer_rfc::text AS issuer_rfc, subtotal::numeric AS subtotal,
                total::numeric AS total, match_status, match_detail, sat_status
         FROM mh.supplier_invoices WHERE order_id = $1 ORDER BY uploaded_at",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(PurchaseOrder {
        summary,
        lines,
        invoices,
    })
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PoAction {
    Approve,
    Cancel,
}

pub async fn po_action(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
    action: PoAction,
    expected_version: i64,
) -> Result<PurchaseOrder, SalesError> {
    require(m, BUY)?;
    let target = match action {
        PoAction::Approve => "approved",
        PoAction::Cancel => "cancelled",
    };
    let n = sqlx::query("UPDATE mh.purchase_orders SET status = $2 WHERE id = $1 AND row_version = $3 AND status <> $2")
        .bind(id)
        .bind(target)
        .bind(expected_version)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(stale_or_missing(tx, "mh.purchase_orders", id).await);
    }
    get_purchase_order(tx, m, id).await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiveLine {
    pub line_id: Uuid,
    #[serde(deserialize_with = "serde_amount::deserialize")]
    pub quantity: Decimal,
}

pub async fn receive(
    tx: &mut Tx,
    m: &Membership,
    po: Uuid,
    lines: Vec<ReceiveLine>,
) -> Result<PurchaseOrder, SalesError> {
    require(m, BUY)?;
    if lines.is_empty() {
        return Err(SalesError::Invalid("sin_partidas_a_recibir".into()));
    }
    for l in &lines {
        let n = sqlx::query(
            "INSERT INTO mh.purchase_receipts (company_id, order_line_id, quantity)
             SELECT mh.current_company_id(), l.id, $3
             FROM mh.purchase_order_lines l WHERE l.id = $2 AND l.order_id = $1",
        )
        .bind(po)
        .bind(l.line_id)
        .bind(l.quantity)
        .execute(&mut **tx)
        .await?
        .rows_affected();
        if n == 0 {
            return Err(SalesError::NotFound);
        }
    }
    get_purchase_order(tx, m, po).await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewStockMovement {
    pub kind: String,
    pub project_id: Uuid,
    #[serde(default)]
    pub budget_line_id: Option<Uuid>,
    #[serde(default)]
    pub product_id: Option<Uuid>,
    pub description: String,
    pub unit: String,
    #[serde(deserialize_with = "serde_amount::deserialize")]
    pub quantity: Decimal,
    #[serde(deserialize_with = "serde_amount::deserialize")]
    pub unit_cost: Decimal,
    #[serde(default)]
    pub employee_ref: Option<String>,
}

/// Salida o devolución de almacén capturada a mano en Nexus por Compras.
/// Solo se registran en Nexus: los eventos de otros sistemas no generan salidas.
pub async fn register_stock_movement(
    tx: &mut Tx,
    m: &Membership,
    mv: NewStockMovement,
) -> Result<Uuid, SalesError> {
    require(m, BUY)?;
    if mv.kind != "issue" && mv.kind != "return" {
        return Err(SalesError::Invalid("kind debe ser issue o return".into()));
    }
    if mv.quantity <= Decimal::ZERO || mv.unit_cost < Decimal::ZERO {
        return Err(SalesError::Invalid("cantidad_o_costo_invalido".into()));
    }
    Ok(sqlx::query_scalar(
        "INSERT INTO mh.stock_movements
           (company_id, kind, project_id, budget_line_id, product_id, description, unit, quantity, unit_cost, employee_ref)
         VALUES (mh.current_company_id(), $1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
    )
    .bind(&mv.kind)
    .bind(mv.project_id)
    .bind(mv.budget_line_id)
    .bind(mv.product_id)
    .bind(mv.description.trim())
    .bind(mv.unit.trim())
    .bind(mv.quantity)
    .bind(mv.unit_cost)
    .bind(mv.employee_ref)
    .fetch_one(&mut **tx)
    .await?)
}

/// Sube el XML del proveedor y lo concilia contra la OC: receptor = RFC de
/// la razón social activa, emisor = RFC del proveedor, subtotal (menos
/// descuento) contra lo recibido. Se guarda aunque no cuadre, marcado
/// `mismatch` con el detalle, para revisión.
pub async fn upload_supplier_invoice(
    tx: &mut Tx,
    m: &Membership,
    po: Uuid,
    xml: &[u8],
) -> Result<SupplierInvoice, SalesError> {
    require(m, &[Role::Purchasing, Role::Billing])?;
    let cfdi = cfdi_xml::parse(xml).map_err(SalesError::Invalid)?;
    let ctx: Option<(String, Option<String>, String, Decimal, String)> = sqlx::query_as(
        "SELECT c.rfc::text, s.rfc::text, o.status, coalesce(sum(l.quantity_received * l.unit_cost), 0), o.currency_id::text
         FROM mh.purchase_orders o
         JOIN mh.companies c ON c.id = o.company_id
         JOIN mh.parties s ON s.company_id = o.company_id AND s.id = o.supplier_id
         LEFT JOIN mh.purchase_order_lines l ON l.company_id = o.company_id AND l.order_id = o.id
         WHERE o.id = $1 GROUP BY 1, 2, 3, 5",
    )
    .bind(po)
    .fetch_optional(&mut **tx)
    .await?;
    let (company_rfc, supplier_rfc, status, received, currency) =
        ctx.ok_or(SalesError::NotFound)?;
    // El receptor DEBE ser la razón social activa: una factura de otra
    // empresa del grupo nunca se registra aquí.
    if cfdi.receiver_rfc != company_rfc {
        return Err(SalesError::Invalid(
            "el_receptor_no_es_la_razon_social_activa".into(),
        ));
    }
    if status == "draft" || status == "cancelled" {
        return Err(SalesError::Conflict("la_oc_no_esta_aprobada".into()));
    }
    let base = cfdi.subtotal - cfdi.discount;
    let mut problems = Vec::new();
    if supplier_rfc.as_deref() != Some(cfdi.issuer_rfc.as_str()) {
        problems.push("emisor_distinto_al_proveedor");
    }
    if cfdi.currency != currency {
        problems.push("moneda_distinta");
    }
    if (base - received.round_dp(2)).abs() > TOLERANCE {
        problems.push("importe_distinto_a_lo_recibido");
    }
    let detail = serde_json::json!({
        "problemas": problems,
        "base_xml": base.to_string(),
        "recibido_oc": received.round_dp(2).to_string(),
        "tipo": cfdi.kind,
    });
    let status = if problems.is_empty() {
        "matched"
    } else {
        "mismatch"
    };
    let hash = Sha256::digest(xml).to_vec();
    Ok(sqlx::query_as::<_, SupplierInvoice>(
        "INSERT INTO mh.supplier_invoices
           (company_id, order_id, sat_uuid, issuer_rfc, receiver_rfc, currency_id, subtotal, total,
            xml_sha256, match_status, match_detail, uploaded_by)
         VALUES (mh.current_company_id(), $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, mh.current_user_id())
         RETURNING id, sat_uuid, issuer_rfc::text AS issuer_rfc, subtotal::numeric AS subtotal,
                   total::numeric AS total, match_status, match_detail, sat_status",
    )
    .bind(po)
    .bind(cfdi.sat_uuid)
    .bind(&cfdi.issuer_rfc)
    .bind(&cfdi.receiver_rfc)
    .bind(&cfdi.currency)
    .bind(cfdi.subtotal)
    .bind(cfdi.total)
    .bind(hash)
    .bind(status)
    .bind(detail)
    .fetch_one(&mut **tx)
    .await?)
}

// ---------------------------------------------------------------------
// Ejecución de la Explosión
// ---------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ExecutionLine {
    pub budget_line_id: Uuid,
    pub sequence: i32,
    pub description: String,
    pub unit: String,
    pub budget_qty: Decimal,
    pub committed_qty: Decimal,
    pub received_qty: Decimal,
    pub issued_qty: Decimal,
    pub returned_qty: Decimal,
    pub pending_qty: Decimal,
    pub budget_amt: Option<Decimal>,
    pub committed_amt: Option<Decimal>,
    pub received_amt: Option<Decimal>,
    pub issued_amt: Option<Decimal>,
    pub returned_amt: Option<Decimal>,
    pub pending_amt: Option<Decimal>,
    /// Alertas: costo superior al presupuestado, exceso acumulado.
    pub over_cost: bool,
    pub over_quantity: bool,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Unbudgeted {
    pub source: String,
    pub ref_folio: Option<String>,
    pub description: String,
    pub unit: String,
    pub quantity: Decimal,
    pub amount: Option<Decimal>,
}

#[derive(Debug, Serialize)]
pub struct Execution {
    pub project_id: Uuid,
    pub costs_visible: bool,
    pub lines: Vec<ExecutionLine>,
    pub unbudgeted: Vec<Unbudgeted>,
    pub totals: Option<ExecutionTotals>,
}

#[derive(Debug, Serialize, Default)]
pub struct ExecutionTotals {
    pub presupuestado: Decimal,
    pub comprometido: Decimal,
    pub recibido: Decimal,
    pub salidas: Decimal,
    pub devoluciones: Decimal,
    pub fuera_de_presupuesto: Decimal,
    pub pendiente: Decimal,
}

pub async fn execution(
    tx: &mut Tx,
    m: &Membership,
    project: Uuid,
) -> Result<Execution, SalesError> {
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
    let lines = sqlx::query_as::<_, ExecutionLine>(
        "SELECT budget_line_id, sequence, description, unit,
                budget_qty::numeric AS budget_qty, committed_qty, received_qty, issued_qty, returned_qty, pending_qty,
                CASE WHEN $2 THEN budget_amt END AS budget_amt,
                CASE WHEN $2 THEN committed_amt END AS committed_amt,
                CASE WHEN $2 THEN received_amt END AS received_amt,
                CASE WHEN $2 THEN issued_amt END AS issued_amt,
                CASE WHEN $2 THEN returned_amt END AS returned_amt,
                CASE WHEN $2 THEN pending_amt END AS pending_amt,
                CASE WHEN $2 THEN over_cost ELSE false END AS over_cost,
                pending_qty < 0 AS over_quantity
         FROM mh.budget_execution WHERE project_id = $1 ORDER BY sequence, budget_line_id",
    )
    .bind(project)
    .bind(costs)
    .fetch_all(&mut **tx)
    .await?;
    let unbudgeted = sqlx::query_as::<_, Unbudgeted>(
        "SELECT source, ref_folio, description, unit, quantity, CASE WHEN $2 THEN amount END AS amount
         FROM mh.unbudgeted_consumption WHERE project_id = $1 AND quantity <> 0",
    )
    .bind(project)
    .bind(costs)
    .fetch_all(&mut **tx)
    .await?;
    let totals = costs.then(|| {
        let s =
            |f: fn(&ExecutionLine) -> Option<Decimal>| lines.iter().filter_map(f).sum::<Decimal>();
        let fuera: Decimal = unbudgeted.iter().filter_map(|u| u.amount).sum();
        let pendiente = s(|l| l.pending_amt) - fuera;
        ExecutionTotals {
            presupuestado: s(|l| l.budget_amt),
            comprometido: s(|l| l.committed_amt),
            recibido: s(|l| l.received_amt),
            salidas: s(|l| l.issued_amt),
            devoluciones: s(|l| l.returned_amt),
            fuera_de_presupuesto: fuera,
            pendiente,
        }
    });
    Ok(Execution {
        project_id: project,
        costs_visible: costs,
        lines,
        unbudgeted,
        totals,
    })
}
