//! Cobranza: cobros de clientes aplicados a facturas timbradas y su Recibo
//! Electrónico de Pago (CFDI tipo P, Pagos 2.0).
//!
//! * Un cobro se aplica completo a una o más facturas del mismo cliente
//!   (anticipos sin factura: pendiente).
//! * El REP solo aplica cuando alguna factura es PPD. Plazo: a más tardar
//!   el día 5 del mes siguiente al pago (regla 2.7.1.32 de la RMF).
//! * Cancelar un cobro con REP timbrado cancela antes el REP (motivo 02).

use crate::invoices::issuer;
use crate::pac::{CancelRequest, Pac};
use crate::{forbid_unless, mx_local, xml, PAYMENT_ROLES, READ_ROLES};
use chrono::{DateTime, NaiveDate, Utc};
use mh_core::money::serde_amount;
use mh_db::{Membership, Tx};
use mh_sales::SalesError;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Allocation {
    pub invoice_id: Uuid,
    pub serie: String,
    pub folio: Option<i64>,
    pub metodo_pago: String,
    pub cfdi_uuid: Option<Uuid>,
    pub amount: Decimal,
    pub num_parcialidad: i32,
    pub saldo_anterior: Decimal,
    pub saldo_insoluto: Decimal,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Payment {
    pub id: Uuid,
    pub customer_id: Uuid,
    pub customer_name: String,
    pub paid_at: DateTime<Utc>,
    pub forma_pago: String,
    pub amount: Decimal,
    pub reference: Option<String>,
    pub status: String,
    pub rep_required: bool,
    pub rep_due_on: NaiveDate,
    /// no_aplica | pendiente | vencido | timbrado | cancelado
    pub rep_status: String,
    pub rep_serie: String,
    pub rep_folio: Option<i64>,
    pub rep_uuid: Option<Uuid>,
    pub rep_stamp_mode: Option<String>,
    pub cancel_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub row_version: i64,
    #[sqlx(skip)]
    pub allocations: Vec<Allocation>,
}

const PAYMENT_SQL: &str = "SELECT p.id, p.customer_id, c.legal_name AS customer_name, p.paid_at, p.forma_pago,
        p.amount::numeric(20,2) AS amount, p.reference, p.status,
        coalesce(s.rep_required, false) AS rep_required, s.rep_due_on,
        CASE WHEN p.rep_cancelled_at IS NOT NULL THEN 'cancelado'
             WHEN p.rep_uuid IS NOT NULL THEN 'timbrado'
             WHEN p.status = 'cancelled' OR NOT coalesce(s.rep_required, false) THEN 'no_aplica'
             WHEN (now() AT TIME ZONE 'UTC' - interval '6 hours')::date > s.rep_due_on THEN 'vencido'
             ELSE 'pendiente' END AS rep_status,
        p.rep_serie, p.rep_folio, p.rep_uuid, p.rep_stamp_mode, p.cancel_reason, p.created_at, p.row_version
   FROM mh.customer_payments p
   JOIN mh.parties c ON c.company_id = p.company_id AND c.id = p.customer_id
   JOIN mh.payment_rep_status s ON s.company_id = p.company_id AND s.payment_id = p.id";

async fn allocations(tx: &mut Tx, payment: Uuid) -> Result<Vec<Allocation>, SalesError> {
    Ok(sqlx::query_as(
        "SELECT a.invoice_id, i.serie, i.folio, i.metodo_pago, i.cfdi_uuid, a.amount::numeric(20,2) AS amount,
                a.num_parcialidad, a.saldo_anterior::numeric(20,2) AS saldo_anterior,
                a.saldo_insoluto::numeric(20,2) AS saldo_insoluto
           FROM mh.payment_allocations a
           JOIN mh.invoices i ON i.company_id = a.company_id AND i.id = a.invoice_id
          WHERE a.payment_id = $1 ORDER BY i.serie, i.folio",
    )
    .bind(payment)
    .fetch_all(&mut **tx)
    .await?)
}

#[derive(Debug, Serialize, Default)]
pub struct Receivables {
    /// Saldo de facturas timbradas vigentes (con IVA).
    pub por_cobrar: Decimal,
    pub facturas_abiertas: i64,
    pub reps_pendientes: i64,
    pub reps_vencidos: i64,
}

#[derive(Debug, Serialize)]
pub struct PaymentList {
    pub resumen: Receivables,
    pub payments: Vec<Payment>,
}

pub async fn list(tx: &mut Tx, m: &Membership) -> Result<PaymentList, SalesError> {
    forbid_unless(m, READ_ROLES)?;
    let mut payments: Vec<Payment> = sqlx::query_as(&format!(
        "{PAYMENT_SQL} ORDER BY p.paid_at DESC, p.created_at DESC LIMIT 500"
    ))
    .fetch_all(&mut **tx)
    .await?;
    for p in &mut payments {
        p.allocations = allocations(tx, p.id).await?;
    }
    let (por_cobrar, facturas_abiertas): (Decimal, i64) = sqlx::query_as(
        "SELECT coalesce(sum(b.saldo * i.tipo_cambio), 0)::numeric(20,2), count(*) FILTER (WHERE b.saldo > 0)
           FROM mh.invoices i JOIN mh.invoice_balances b ON b.company_id = i.company_id AND b.invoice_id = i.id
          WHERE i.status = 'stamped'",
    )
    .fetch_one(&mut **tx)
    .await?;
    let resumen = Receivables {
        por_cobrar,
        facturas_abiertas,
        reps_pendientes: payments
            .iter()
            .filter(|p| p.rep_status == "pendiente")
            .count() as i64,
        reps_vencidos: payments
            .iter()
            .filter(|p| p.rep_status == "vencido")
            .count() as i64,
    };
    Ok(PaymentList { resumen, payments })
}

pub async fn get(tx: &mut Tx, m: &Membership, id: Uuid) -> Result<Payment, SalesError> {
    forbid_unless(m, READ_ROLES)?;
    load(tx, id).await
}

async fn load(tx: &mut Tx, id: Uuid) -> Result<Payment, SalesError> {
    let mut p: Payment = sqlx::query_as(&format!("{PAYMENT_SQL} WHERE p.id = $1"))
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(SalesError::NotFound)?;
    p.allocations = allocations(tx, id).await?;
    Ok(p)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewAllocation {
    pub invoice_id: Uuid,
    #[serde(with = "serde_amount")]
    pub amount: Decimal,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPayment {
    pub customer_id: Uuid,
    pub paid_at: DateTime<Utc>,
    pub forma_pago: String,
    #[serde(with = "serde_amount")]
    pub amount: Decimal,
    #[serde(default)]
    pub reference: Option<String>,
    pub allocations: Vec<NewAllocation>,
}

pub async fn create(tx: &mut Tx, m: &Membership, n: NewPayment) -> Result<Payment, SalesError> {
    forbid_unless(m, PAYMENT_ROLES)?;
    if n.allocations.is_empty() || n.allocations.len() > 100 {
        return Err(SalesError::Invalid(
            "aplica el cobro a 1–100 facturas".into(),
        ));
    }
    let suma: Decimal = n.allocations.iter().map(|a| a.amount).sum();
    if suma != n.amount {
        return Err(SalesError::Invalid(
            "el cobro se aplica completo: la suma de aplicaciones debe igualar el monto (anticipos aún no soportados)"
                .into(),
        ));
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO mh.customer_payments (company_id, customer_id, paid_at, forma_pago, amount, reference)
         VALUES (mh.current_company_id(), $1, $2, $3, $4, nullif(btrim($5), '')) RETURNING id",
    )
    .bind(n.customer_id)
    .bind(n.paid_at)
    .bind(&n.forma_pago)
    .bind(n.amount)
    .bind(n.reference.as_deref())
    .fetch_one(&mut **tx)
    .await?;
    for a in &n.allocations {
        sqlx::query(
            "INSERT INTO mh.payment_allocations (company_id, payment_id, invoice_id, amount,
                                                 num_parcialidad, saldo_anterior, saldo_insoluto)
             VALUES (mh.current_company_id(), $1, $2, $3, 1, 0, 0)",
        )
        .bind(id)
        .bind(a.invoice_id)
        .bind(a.amount)
        .execute(&mut **tx)
        .await?;
    }
    load(tx, id).await
}

async fn lock(tx: &mut Tx, id: Uuid, row_version: i64) -> Result<String, SalesError> {
    let (status, rv): (String, i64) = sqlx::query_as(
        "SELECT status, row_version FROM mh.customer_payments WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(SalesError::NotFound)?;
    if rv != row_version {
        return Err(SalesError::Conflict("el cobro cambió; recarga".into()));
    }
    Ok(status)
}

#[derive(sqlx::FromRow)]
struct RepHead {
    rep_serie: String,
    rep_folio: i64,
    paid_at: DateTime<Utc>,
    forma_pago: String,
    reference: Option<String>,
    rfc: Option<String>,
    tax_regime: Option<String>,
    postal_code: Option<String>,
}

#[derive(sqlx::FromRow)]
struct RepDoc {
    invoice_id: Uuid,
    cfdi_uuid: Uuid,
    serie: String,
    folio: i64,
    total: Decimal,
    amount: Decimal,
    num_parcialidad: i32,
    saldo_anterior: Decimal,
    saldo_insoluto: Decimal,
}

#[derive(sqlx::FromRow)]
struct Group {
    tax_rate: Decimal,
    iva_retention_rate: Decimal,
    base: Decimal,
    iva: Decimal,
    retencion: Decimal,
}

pub async fn stamp_rep(
    tx: &mut Tx,
    m: &Membership,
    pac: Option<&Pac>,
    id: Uuid,
    row_version: i64,
) -> Result<Payment, SalesError> {
    forbid_unless(m, PAYMENT_ROLES)?;
    let pac = pac.ok_or(SalesError::Unavailable)?;
    if lock(tx, id, row_version).await? != "active" {
        return Err(SalesError::Conflict("el cobro está cancelado".into()));
    }
    let current = load(tx, id).await?;
    if current.rep_uuid.is_some() {
        return Err(SalesError::Conflict("el REP ya está timbrado".into()));
    }
    if !current.rep_required {
        return Err(SalesError::Invalid(
            "el REP solo aplica a cobros de facturas PPD".into(),
        ));
    }
    sqlx::query(
        "UPDATE mh.customer_payments SET rep_folio = 1 WHERE id = $1 AND rep_folio IS NULL",
    )
    .bind(id)
    .execute(&mut **tx)
    .await?;
    let h: RepHead = sqlx::query_as(
        "SELECT p.rep_serie, p.rep_folio, p.paid_at, p.forma_pago, p.reference,
                c.rfc::text AS rfc, c.tax_regime, c.postal_code::text AS postal_code
           FROM mh.customer_payments p
           JOIN mh.parties c ON c.company_id = p.company_id AND c.id = p.customer_id
          WHERE p.id = $1",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    let (Some(rfc), Some(regimen), Some(cp)) = (h.rfc, h.tax_regime, h.postal_code) else {
        return Err(SalesError::Invalid(
            "el cliente no tiene RFC, régimen fiscal y código postal".into(),
        ));
    };
    // Solo las facturas PPD van en el REP (las PUE ya se pagaron "en una exhibición").
    let docs: Vec<RepDoc> = sqlx::query_as(
        "SELECT a.invoice_id, i.cfdi_uuid, i.serie, i.folio, i.total::numeric AS total,
                a.amount::numeric AS amount, a.num_parcialidad, a.saldo_anterior::numeric AS saldo_anterior,
                a.saldo_insoluto::numeric AS saldo_insoluto
           FROM mh.payment_allocations a
           JOIN mh.invoices i ON i.company_id = a.company_id AND i.id = a.invoice_id
          WHERE a.payment_id = $1 AND i.metodo_pago = 'PPD' ORDER BY i.serie, i.folio",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    let receptor_nombre: String =
        sqlx::query_scalar("SELECT receptor_nombre FROM mh.invoices WHERE id = $1")
            .bind(docs.first().map(|d| d.invoice_id))
            .fetch_one(&mut **tx)
            .await?;
    let mut doctos = Vec::new();
    for d in docs {
        let grupos: Vec<Group> = sqlx::query_as(
            "SELECT tax_rate, iva_retention_rate, sum(importe) AS base, sum(iva) AS iva,
                    sum(iva_retenido) AS retencion
               FROM mh.invoice_lines WHERE invoice_id = $1 AND objeto_imp = '02'
              GROUP BY tax_rate, iva_retention_rate ORDER BY tax_rate DESC",
        )
        .bind(d.invoice_id)
        .fetch_all(&mut **tx)
        .await?;
        doctos.push(xml::DoctoRelacionado {
            uuid: d.cfdi_uuid,
            serie: d.serie,
            folio: d.folio,
            num_parcialidad: d.num_parcialidad,
            saldo_anterior: d.saldo_anterior,
            pagado: d.amount,
            saldo_insoluto: d.saldo_insoluto,
            total_factura: d.total,
            grupos: grupos
                .into_iter()
                .map(|g| xml::TaxGroup {
                    tasa: g.tax_rate,
                    base: g.base,
                    iva: g.iva,
                    tasa_retencion: g.iva_retention_rate,
                    retencion: g.retencion,
                })
                .collect(),
        });
    }
    let monto: Decimal = doctos.iter().map(|d| d.pagado).sum();
    let (emisor, lugar) = issuer(tx).await?;
    let now = Utc::now();
    let doc = xml::Pago {
        serie: h.rep_serie,
        folio: h.rep_folio,
        fecha: mx_local(now),
        lugar_expedicion: lugar,
        emisor,
        receptor_rfc: rfc,
        receptor_nombre,
        receptor_cp: cp,
        receptor_regimen: regimen,
        fecha_pago: mx_local(h.paid_at),
        forma_pago: h.forma_pago,
        monto,
        num_operacion: h.reference,
        doctos,
    };
    let st = pac
        .stamp(&xml::pago(&doc))
        .await
        .map_err(|e| SalesError::Invalid(e.to_string()))?;
    sqlx::query(
        "UPDATE mh.customer_payments SET rep_uuid = $2, rep_stamp_mode = $3, rep_xml = $4, rep_issued_at = $5
          WHERE id = $1",
    )
    .bind(id)
    .bind(st.uuid)
    .bind(st.mode)
    .bind(&st.xml)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    load(tx, id).await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelPayment {
    pub row_version: i64,
    pub reason: String,
}

pub async fn cancel(
    tx: &mut Tx,
    m: &Membership,
    pac: Option<&Pac>,
    id: Uuid,
    c: CancelPayment,
) -> Result<Payment, SalesError> {
    forbid_unless(m, PAYMENT_ROLES)?;
    let reason = c.reason.trim();
    if reason.is_empty() || reason.chars().count() > 500 {
        return Err(SalesError::Invalid(
            "indica el motivo (1–500 caracteres)".into(),
        ));
    }
    if lock(tx, id, c.row_version).await? != "active" {
        return Err(SalesError::Conflict("el cobro ya está cancelado".into()));
    }
    let rep: Option<Uuid> = sqlx::query_scalar(
        "SELECT rep_uuid FROM mh.customer_payments WHERE id = $1 AND rep_cancelled_at IS NULL",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    let rep_cancelled = if let Some(uuid) = rep {
        let pac = pac.ok_or(SalesError::Unavailable)?;
        let (emisor, _) = issuer(tx).await?;
        pac.cancel(CancelRequest {
            emisor_rfc: &emisor.rfc,
            uuid,
            motivo: "02",
            folio_sustitucion: None,
        })
        .await
        .map_err(|e| SalesError::Invalid(e.to_string()))?;
        true
    } else {
        false
    };
    sqlx::query(
        "UPDATE mh.customer_payments
            SET status = 'cancelled', cancelled_at = now(), cancel_reason = $2,
                rep_cancelled_at = CASE WHEN $3 THEN now() ELSE rep_cancelled_at END
          WHERE id = $1",
    )
    .bind(id)
    .bind(reason)
    .bind(rep_cancelled)
    .execute(&mut **tx)
    .await?;
    load(tx, id).await
}

pub async fn rep_xml(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
) -> Result<(String, String), SalesError> {
    forbid_unless(m, READ_ROLES)?;
    let (name, xml): (String, Option<String>) = sqlx::query_as(
        "SELECT rep_serie || coalesce(rep_folio::text, 'BORRADOR'), rep_xml
           FROM mh.customer_payments WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(SalesError::NotFound)?;
    let xml = xml.ok_or_else(|| SalesError::Conflict("el cobro no tiene REP timbrado".into()))?;
    Ok((format!("{name}.xml"), xml))
}
