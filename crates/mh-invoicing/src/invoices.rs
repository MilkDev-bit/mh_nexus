//! Facturas de ingreso (CFDI 4.0 tipo I) desde la Orden de Venta.
//!
//! Permisos: Facturación (o admin) crea, timbra, descarta y cancela;
//! Facturación, Pagos y Ventas consultan. La BD repite las reglas fiscales
//! (ver `migrations/007_invoicing.sql`); aquí se arman el XML y la llamada
//! al PAC.

use crate::pac::{CancelOutcome, CancelRequest, Pac};
use crate::{forbid_unless, mx_local, xml, READ_ROLES, WRITE_ROLES};
use chrono::{DateTime, Utc};
use mh_core::money::serde_amount;
use mh_db::{Membership, Tx};
use mh_sales::SalesError;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct InvoiceSummary {
    pub id: Uuid,
    pub serie: String,
    pub folio: Option<i64>,
    pub status: String,
    pub sales_order_id: Uuid,
    pub sales_order_folio: String,
    pub project_id: Option<Uuid>,
    pub project_name: Option<String>,
    pub customer_id: Uuid,
    pub receptor_nombre: String,
    pub receptor_rfc: String,
    pub metodo_pago: String,
    pub forma_pago: String,
    pub currency_id: String,
    pub subtotal: Decimal,
    pub total: Decimal,
    pub pagado: Decimal,
    pub saldo: Decimal,
    pub issued_at: Option<DateTime<Utc>>,
    pub cfdi_uuid: Option<Uuid>,
    pub stamp_mode: Option<String>,
    pub created_at: DateTime<Utc>,
    pub row_version: i64,
}

const SUMMARY_SQL: &str = "SELECT i.id, i.serie, i.folio, i.status, i.sales_order_id, so.folio AS sales_order_folio,
        i.project_id, p.name AS project_name, i.customer_id, i.receptor_nombre, i.receptor_rfc::text AS receptor_rfc,
        i.metodo_pago, i.forma_pago, i.currency_id::text AS currency_id,
        i.subtotal::numeric(20,2) AS subtotal, i.total::numeric(20,2) AS total,
        b.pagado::numeric(20,2) AS pagado,
        (CASE WHEN i.status IN ('stamped', 'cancel_pending') THEN b.saldo ELSE 0 END)::numeric(20,2) AS saldo,
        i.issued_at, i.cfdi_uuid, i.stamp_mode, i.created_at, i.row_version
   FROM mh.invoices i
   JOIN mh.sales_orders so ON so.company_id = i.company_id AND so.id = i.sales_order_id
   JOIN mh.invoice_balances b ON b.company_id = i.company_id AND b.invoice_id = i.id
   LEFT JOIN mh.projects p ON p.company_id = i.company_id AND p.id = i.project_id";

#[derive(Debug, Default, Deserialize)]
pub struct ListFilter {
    pub status: Option<String>,
    pub customer_id: Option<Uuid>,
    /// Solo timbradas con saldo (cuentas por cobrar).
    #[serde(default)]
    pub open: bool,
}

pub async fn list(
    tx: &mut Tx,
    m: &Membership,
    f: &ListFilter,
) -> Result<Vec<InvoiceSummary>, SalesError> {
    forbid_unless(m, READ_ROLES)?;
    let rows = sqlx::query_as(&format!(
        "{SUMMARY_SQL}
          WHERE ($1::text IS NULL OR i.status = $1)
            AND ($2::uuid IS NULL OR i.customer_id = $2)
            AND (NOT $3 OR (i.status = 'stamped' AND b.saldo > 0))
          ORDER BY i.created_at DESC LIMIT 500"
    ))
    .bind(f.status.as_deref())
    .bind(f.customer_id)
    .bind(f.open)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows)
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct InvoiceLine {
    pub id: Uuid,
    pub sales_order_line_id: Uuid,
    pub sequence: i32,
    pub clave_prod_serv: String,
    pub clave_unidad: String,
    pub no_identificacion: Option<String>,
    pub description: String,
    pub unit: String,
    pub quantity: Decimal,
    pub unit_price: Decimal,
    pub objeto_imp: String,
    pub tax_rate: Decimal,
    pub iva_retention_rate: Decimal,
    pub importe: Decimal,
    pub iva: Decimal,
    pub iva_retenido: Decimal,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AppliedPayment {
    pub payment_id: Uuid,
    pub paid_at: DateTime<Utc>,
    pub forma_pago: String,
    pub amount: Decimal,
    pub num_parcialidad: i32,
    pub saldo_insoluto: Decimal,
    pub status: String,
    pub rep_uuid: Option<Uuid>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Related {
    pub id: Uuid,
    pub serie: String,
    pub folio: Option<i64>,
    pub status: String,
    pub cfdi_uuid: Option<Uuid>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Header {
    pub receptor_regimen: String,
    pub receptor_cp: String,
    pub uso_cfdi: String,
    pub condiciones_pago: Option<String>,
    pub tipo_cambio: Decimal,
    pub iva_trasladado: Decimal,
    pub iva_retenido: Decimal,
    pub cancel_motivo: Option<String>,
    pub cancel_replacement_uuid: Option<Uuid>,
    pub cancel_requested_at: Option<DateTime<Utc>>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub stamped_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct InvoiceDetail {
    #[serde(flatten)]
    pub summary: InvoiceSummary,
    #[serde(flatten)]
    pub header: Header,
    pub lines: Vec<InvoiceLine>,
    pub payments: Vec<AppliedPayment>,
    pub replaces: Option<Related>,
    pub replaced_by: Vec<Related>,
}

pub async fn get(tx: &mut Tx, m: &Membership, id: Uuid) -> Result<InvoiceDetail, SalesError> {
    forbid_unless(m, READ_ROLES)?;
    load(tx, id).await
}

async fn load(tx: &mut Tx, id: Uuid) -> Result<InvoiceDetail, SalesError> {
    let summary: InvoiceSummary = sqlx::query_as(&format!("{SUMMARY_SQL} WHERE i.id = $1"))
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(SalesError::NotFound)?;
    let header: Header = sqlx::query_as(
        "SELECT receptor_regimen, receptor_cp::text AS receptor_cp, uso_cfdi, condiciones_pago,
                tipo_cambio::numeric AS tipo_cambio, iva_trasladado::numeric(20,2) AS iva_trasladado,
                iva_retenido::numeric(20,2) AS iva_retenido, cancel_motivo, cancel_replacement_uuid,
                cancel_requested_at, cancelled_at, stamped_at
           FROM mh.invoices WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    let lines = sqlx::query_as(
        "SELECT id, sales_order_line_id, sequence, clave_prod_serv, clave_unidad, no_identificacion,
                description, unit, quantity::numeric AS quantity, unit_price::numeric AS unit_price,
                objeto_imp, tax_rate, iva_retention_rate, importe, iva, iva_retenido
           FROM mh.invoice_lines WHERE invoice_id = $1 ORDER BY sequence, id",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    let payments = sqlx::query_as(
        "SELECT p.id AS payment_id, p.paid_at, p.forma_pago, a.amount::numeric(20,2) AS amount,
                a.num_parcialidad, a.saldo_insoluto::numeric(20,2) AS saldo_insoluto, p.status, p.rep_uuid
           FROM mh.payment_allocations a
           JOIN mh.customer_payments p ON p.company_id = a.company_id AND p.id = a.payment_id
          WHERE a.invoice_id = $1 ORDER BY p.paid_at, a.num_parcialidad",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    let replaces = sqlx::query_as(
        "SELECT r.id, r.serie, r.folio, r.status, r.cfdi_uuid FROM mh.invoices i
           JOIN mh.invoices r ON r.company_id = i.company_id AND r.id = i.replaces_invoice_id
          WHERE i.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let replaced_by = sqlx::query_as(
        "SELECT id, serie, folio, status, cfdi_uuid FROM mh.invoices
          WHERE replaces_invoice_id = $1 ORDER BY created_at",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(InvoiceDetail {
        summary,
        header,
        lines,
        payments,
        replaces,
        replaced_by,
    })
}

// ---------------------------------------------------------------------
// Qué falta por facturar de una OV
// ---------------------------------------------------------------------
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct InvoiceableLine {
    pub id: Uuid,
    pub sequence: i32,
    pub description: String,
    pub unit: String,
    pub quantity: Decimal,
    pub unit_price: Decimal,
    pub tax_rate: Decimal,
    pub facturado: Decimal,
    pub disponible: Decimal,
    pub clave_prod_serv: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct CustomerFiscal {
    pub id: Uuid,
    pub legal_name: String,
    pub rfc: Option<String>,
    pub tax_regime: Option<String>,
    pub postal_code: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Invoiceable {
    pub sales_order_id: Uuid,
    pub folio: String,
    pub status: String,
    pub currency_id: String,
    pub customer: CustomerFiscal,
    /// Faltantes en los datos fiscales del cliente (vacío = se puede facturar).
    pub faltantes: Vec<&'static str>,
    pub lines: Vec<InvoiceableLine>,
    pub invoices: Vec<InvoiceSummary>,
}

pub async fn invoiceable(
    tx: &mut Tx,
    m: &Membership,
    order: Uuid,
) -> Result<Invoiceable, SalesError> {
    forbid_unless(m, READ_ROLES)?;
    let (folio, status, currency_id, customer_id): (String, String, String, Uuid) = sqlx::query_as(
        "SELECT folio, status, currency_id::text, customer_id FROM mh.sales_orders WHERE id = $1",
    )
    .bind(order)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(SalesError::NotFound)?;
    let customer: CustomerFiscal = sqlx::query_as(
        "SELECT id, legal_name, rfc::text AS rfc, tax_regime, postal_code::text AS postal_code
           FROM mh.parties WHERE id = $1",
    )
    .bind(customer_id)
    .fetch_one(&mut **tx)
    .await?;
    let mut faltantes = Vec::new();
    if customer.rfc.is_none() {
        faltantes.push("rfc");
    }
    if customer.tax_regime.is_none() {
        faltantes.push("regimen_fiscal");
    }
    if customer.postal_code.is_none() {
        faltantes.push("codigo_postal");
    }
    if status != "sale_order" {
        faltantes.push("orden_no_confirmada");
    }
    let lines = sqlx::query_as(
        "SELECT l.id, l.sequence, l.description, l.unit, l.quantity::numeric AS quantity,
                l.unit_price::numeric AS unit_price, l.tax_rate,
                coalesce(f.qty, 0) AS facturado, l.quantity - coalesce(f.qty, 0) AS disponible,
                pr.sat_product_key AS clave_prod_serv
           FROM mh.sales_order_lines l
           LEFT JOIN mh.products pr ON pr.company_id = l.company_id AND pr.id = l.product_id
           LEFT JOIN LATERAL (
             SELECT sum(il.quantity) AS qty FROM mh.invoice_lines il
               JOIN mh.invoices i ON i.company_id = il.company_id AND i.id = il.invoice_id
              WHERE il.company_id = l.company_id AND il.sales_order_line_id = l.id
                AND mh.invoice_is_live(i.status)
                AND NOT EXISTS (SELECT 1 FROM mh.invoices s WHERE s.company_id = i.company_id
                                  AND s.replaces_invoice_id = i.id AND mh.invoice_is_live(s.status))
           ) f ON true
          WHERE l.order_id = $1 ORDER BY l.sequence, l.id",
    )
    .bind(order)
    .fetch_all(&mut **tx)
    .await?;
    let invoices = sqlx::query_as(&format!(
        "{SUMMARY_SQL} WHERE i.sales_order_id = $1 ORDER BY i.created_at"
    ))
    .bind(order)
    .fetch_all(&mut **tx)
    .await?;
    Ok(Invoiceable {
        sales_order_id: order,
        folio,
        status,
        currency_id,
        customer,
        faltantes,
        lines,
        invoices,
    })
}

// ---------------------------------------------------------------------
// Crear borrador
// ---------------------------------------------------------------------
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewInvoiceLine {
    pub sales_order_line_id: Uuid,
    #[serde(with = "serde_amount")]
    pub quantity: Decimal,
    #[serde(default)]
    pub clave_prod_serv: Option<String>,
    pub clave_unidad: String,
    #[serde(default)]
    pub no_identificacion: Option<String>,
    #[serde(default)]
    pub objeto_imp: Option<String>,
    #[serde(default, with = "serde_amount::option")]
    pub iva_retention_rate: Option<Decimal>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewInvoice {
    #[serde(default)]
    pub serie: Option<String>,
    pub uso_cfdi: String,
    pub metodo_pago: String,
    pub forma_pago: String,
    #[serde(default)]
    pub condiciones_pago: Option<String>,
    /// Nombre tal como aparece en la Constancia de Situación Fiscal, sin
    /// régimen societario. Si falta, se usa el nombre del cliente.
    #[serde(default)]
    pub receptor_nombre: Option<String>,
    #[serde(default, with = "serde_amount::option")]
    pub tipo_cambio: Option<Decimal>,
    #[serde(default)]
    pub project_id: Option<Uuid>,
    #[serde(default)]
    pub replaces_invoice_id: Option<Uuid>,
    pub lines: Vec<NewInvoiceLine>,
}

pub async fn create(
    tx: &mut Tx,
    m: &Membership,
    order: Uuid,
    n: NewInvoice,
) -> Result<InvoiceDetail, SalesError> {
    forbid_unless(m, WRITE_ROLES)?;
    if n.lines.is_empty() || n.lines.len() > 300 {
        return Err(SalesError::Invalid(
            "la factura lleva de 1 a 300 partidas".into(),
        ));
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO mh.invoices (company_id, serie, sales_order_id, project_id, receptor_nombre,
                                  uso_cfdi, metodo_pago, forma_pago, condiciones_pago, tipo_cambio,
                                  replaces_invoice_id,
                                  receptor_rfc, receptor_regimen, receptor_cp, customer_id)
         SELECT mh.current_company_id(), coalesce($1, 'F'), $2, $3, $4, $5, $6, $7, nullif(btrim($8), ''),
                coalesce($9, 1), $10,
                -- marcadores: el trigger los reemplaza con los datos de la OV
                'XAXX010101000', '616', '00000', so.customer_id
           FROM mh.sales_orders so WHERE so.id = $2
         RETURNING id",
    )
    .bind(n.serie.as_deref())
    .bind(order)
    .bind(n.project_id)
    .bind(n.receptor_nombre.as_deref())
    .bind(&n.uso_cfdi)
    .bind(&n.metodo_pago)
    .bind(&n.forma_pago)
    .bind(n.condiciones_pago.as_deref())
    .bind(n.tipo_cambio)
    .bind(n.replaces_invoice_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(SalesError::NotFound)?;
    for l in &n.lines {
        sqlx::query(
            "INSERT INTO mh.invoice_lines (company_id, invoice_id, sales_order_line_id, quantity,
                                           clave_prod_serv, clave_unidad, no_identificacion, objeto_imp,
                                           iva_retention_rate, description, unit, unit_price, tax_rate)
             VALUES (mh.current_company_id(), $1, $2, $3, $4, upper(btrim($5)), nullif(btrim($6), ''),
                     coalesce($7, '02'), coalesce($8, 0),
                     '-', '-', 0, 0)",
        )
        .bind(id)
        .bind(l.sales_order_line_id)
        .bind(l.quantity)
        .bind(l.clave_prod_serv.as_deref().map(str::trim))
        .bind(&l.clave_unidad)
        .bind(l.no_identificacion.as_deref())
        .bind(l.objeto_imp.as_deref())
        .bind(l.iva_retention_rate)
        .execute(&mut **tx)
        .await?;
    }
    load(tx, id).await
}

// ---------------------------------------------------------------------
// Timbrar, descartar, cancelar
// ---------------------------------------------------------------------
async fn lock(tx: &mut Tx, id: Uuid, row_version: i64) -> Result<String, SalesError> {
    let (status, rv): (String, i64) =
        sqlx::query_as("SELECT status, row_version FROM mh.invoices WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(SalesError::NotFound)?;
    if rv != row_version {
        return Err(SalesError::Conflict("la factura cambió; recarga".into()));
    }
    Ok(status)
}

#[derive(sqlx::FromRow)]
struct Issuer {
    rfc: String,
    legal_name: String,
    tax_regime: String,
    postal_code: String,
}

/// Emisor (razón social activa) y su CP como LugarExpedicion.
pub(crate) async fn issuer(tx: &mut Tx) -> Result<(xml::Party, String), SalesError> {
    let i: Issuer = sqlx::query_as(
        "SELECT rfc::text AS rfc, legal_name, tax_regime, postal_code::text AS postal_code
           FROM mh.companies WHERE id = mh.current_company_id()",
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok((
        xml::Party {
            rfc: i.rfc,
            nombre: i.legal_name.trim().to_uppercase(),
            regimen: i.tax_regime,
        },
        i.postal_code,
    ))
}

#[derive(sqlx::FromRow)]
struct StampRow {
    serie: String,
    folio: i64,
    forma_pago: String,
    metodo_pago: String,
    condiciones_pago: Option<String>,
    currency_id: String,
    tipo_cambio: Decimal,
    exportacion: String,
    receptor_rfc: String,
    receptor_nombre: String,
    receptor_cp: String,
    receptor_regimen: String,
    uso_cfdi: String,
    sustituye: Option<Uuid>,
    subtotal: Decimal,
    total: Decimal,
}

pub async fn stamp(
    tx: &mut Tx,
    m: &Membership,
    pac: Option<&Pac>,
    id: Uuid,
    row_version: i64,
) -> Result<InvoiceDetail, SalesError> {
    forbid_unless(m, WRITE_ROLES)?;
    let pac = pac.ok_or(SalesError::Unavailable)?;
    if lock(tx, id, row_version).await? != "draft" {
        return Err(SalesError::Conflict("solo se timbra un borrador".into()));
    }
    // Folio de la serie: lo asigna la BD (el valor enviado se ignora).
    sqlx::query("UPDATE mh.invoices SET folio = 1 WHERE id = $1 AND folio IS NULL")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    let r: StampRow = sqlx::query_as(
        "SELECT i.serie, i.folio, i.forma_pago, i.metodo_pago, i.condiciones_pago,
                i.currency_id::text AS currency_id, i.tipo_cambio::numeric AS tipo_cambio, i.exportacion,
                i.receptor_rfc::text AS receptor_rfc, i.receptor_nombre, i.receptor_cp::text AS receptor_cp,
                i.receptor_regimen, i.uso_cfdi, r.cfdi_uuid AS sustituye,
                i.subtotal::numeric AS subtotal, i.total::numeric AS total
           FROM mh.invoices i
           LEFT JOIN mh.invoices r ON r.company_id = i.company_id AND r.id = i.replaces_invoice_id
          WHERE i.id = $1",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    let lines: Vec<InvoiceLine> = sqlx::query_as(
        "SELECT id, sales_order_line_id, sequence, clave_prod_serv, clave_unidad, no_identificacion,
                description, unit, quantity::numeric AS quantity, unit_price::numeric AS unit_price,
                objeto_imp, tax_rate, iva_retention_rate, importe, iva, iva_retenido
           FROM mh.invoice_lines WHERE invoice_id = $1 ORDER BY sequence, id",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    if lines.is_empty() {
        return Err(SalesError::Invalid("la factura no tiene partidas".into()));
    }
    let (emisor, lugar) = issuer(tx).await?;
    let now = Utc::now();
    let doc = xml::Ingreso {
        serie: r.serie,
        folio: r.folio,
        fecha: mx_local(now),
        forma_pago: r.forma_pago,
        metodo_pago: r.metodo_pago,
        condiciones: r.condiciones_pago,
        moneda: r.currency_id,
        tipo_cambio: r.tipo_cambio,
        exportacion: r.exportacion,
        lugar_expedicion: lugar,
        emisor,
        receptor: xml::Receptor {
            rfc: r.receptor_rfc,
            nombre: r.receptor_nombre,
            cp: r.receptor_cp,
            regimen: r.receptor_regimen,
            uso: r.uso_cfdi,
        },
        sustituye: r.sustituye,
        conceptos: lines
            .into_iter()
            .map(|l| xml::Concepto {
                clave_prod_serv: l.clave_prod_serv,
                no_identificacion: l.no_identificacion,
                cantidad: l.quantity,
                clave_unidad: l.clave_unidad,
                unidad: l.unit,
                descripcion: l.description,
                valor_unitario: l.unit_price,
                importe: l.importe,
                objeto_imp: l.objeto_imp,
                tasa_iva: l.tax_rate,
                iva: l.iva,
                tasa_retencion: l.iva_retention_rate,
                retencion: l.iva_retenido,
            })
            .collect(),
        subtotal: r.subtotal,
        total: r.total,
    };
    let unsigned = xml::ingreso(&doc);
    let st = pac
        .stamp(&unsigned)
        .await
        .map_err(|e| SalesError::Invalid(e.to_string()))?;
    sqlx::query(
        "UPDATE mh.invoices SET status = 'stamped', issued_at = $2, cfdi_uuid = $3, stamp_mode = $4, xml = $5
          WHERE id = $1",
    )
    .bind(id)
    .bind(now)
    .bind(st.uuid)
    .bind(st.mode)
    .bind(&st.xml)
    .execute(&mut **tx)
    .await?;
    load(tx, id).await
}

pub async fn discard(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
    row_version: i64,
) -> Result<InvoiceDetail, SalesError> {
    forbid_unless(m, WRITE_ROLES)?;
    if lock(tx, id, row_version).await? != "draft" {
        return Err(SalesError::Conflict("solo se descarta un borrador".into()));
    }
    sqlx::query("UPDATE mh.invoices SET status = 'discarded' WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    load(tx, id).await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelInvoice {
    pub row_version: i64,
    pub motivo: String,
    /// Factura (ya timbrada) que sustituye a esta: obligatoria con motivo 01.
    #[serde(default)]
    pub replacement_invoice_id: Option<Uuid>,
}

pub async fn cancel(
    tx: &mut Tx,
    m: &Membership,
    pac: Option<&Pac>,
    id: Uuid,
    c: CancelInvoice,
) -> Result<InvoiceDetail, SalesError> {
    forbid_unless(m, WRITE_ROLES)?;
    let pac = pac.ok_or(SalesError::Unavailable)?;
    if !["01", "02", "03", "04"].contains(&c.motivo.as_str()) {
        return Err(SalesError::Invalid("motivo de cancelación inválido".into()));
    }
    if lock(tx, id, c.row_version).await? != "stamped" {
        return Err(SalesError::Conflict(
            "solo se cancela una factura timbrada".into(),
        ));
    }
    let replacement: Option<Uuid> = match (c.motivo.as_str(), c.replacement_invoice_id) {
        ("01", Some(r)) => Some(
            sqlx::query_scalar::<_, Option<Uuid>>(
                "SELECT cfdi_uuid FROM mh.invoices WHERE id = $1 AND replaces_invoice_id = $2
                    AND status = 'stamped'",
            )
            .bind(r)
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?
            .flatten()
            .ok_or_else(|| {
                SalesError::Invalid(
                    "la sustituta debe estar timbrada y relacionada a esta factura".into(),
                )
            })?,
        ),
        ("01", None) => {
            return Err(SalesError::Invalid(
                "motivo 01: primero timbra la factura que sustituye a esta".into(),
            ))
        }
        (_, Some(_)) => {
            return Err(SalesError::Invalid(
                "solo el motivo 01 lleva factura sustituta".into(),
            ))
        }
        _ => None,
    };
    let uuid: Uuid = sqlx::query_scalar("SELECT cfdi_uuid FROM mh.invoices WHERE id = $1")
        .bind(id)
        .fetch_one(&mut **tx)
        .await?;
    let (emisor, _) = issuer(tx).await?;
    let outcome = pac
        .cancel(CancelRequest {
            emisor_rfc: &emisor.rfc,
            uuid,
            motivo: &c.motivo,
            folio_sustitucion: replacement,
        })
        .await
        .map_err(|e| SalesError::Invalid(e.to_string()))?;
    let status = match outcome {
        CancelOutcome::Cancelled => "cancelled",
        CancelOutcome::PendingAcceptance => "cancel_pending",
    };
    sqlx::query(
        "UPDATE mh.invoices SET status = $2, cancel_motivo = $3, cancel_replacement_uuid = $4 WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(&c.motivo)
    .bind(replacement)
    .execute(&mut **tx)
    .await?;
    load(tx, id).await
}

/// XML guardado (solo facturas timbradas).
pub async fn xml(tx: &mut Tx, m: &Membership, id: Uuid) -> Result<(String, String), SalesError> {
    forbid_unless(m, READ_ROLES)?;
    let (name, xml): (String, Option<String>) = sqlx::query_as(
        "SELECT serie || coalesce(folio::text, 'BORRADOR') || '_' || receptor_rfc, xml
           FROM mh.invoices WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(SalesError::NotFound)?;
    let xml = xml.ok_or_else(|| SalesError::Conflict("la factura no está timbrada".into()))?;
    Ok((format!("{name}.xml"), xml))
}
