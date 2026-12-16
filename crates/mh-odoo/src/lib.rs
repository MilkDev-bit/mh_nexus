//! Migrador histórico de Odoo (`odoo-migrator`).
//!
//! 1. `stage`: valida el paquete `mh-odoo-v1`, lo guarda en el área de
//!    preparación y propone enlaces a obra (Project Linker).
//! 2. `set_link`: el admin corrige enlaces en la vista previa.
//! 3. `commit`: en UNA transacción crea clientes/proveedores, órdenes de
//!    venta (conservando su folio S00xxx), obras con su Explosión de
//!    Insumos, y archiva facturas (con su UUID del SAT, sin timbrar de
//!    nuevo) y gastos. Idempotente por `odoo_ref`: lo que ya existe se omite.
//!
//! Solo admin. Facturas y gastos históricos no entran a la rentabilidad.

pub mod linker;
pub mod package;

use chrono::{DateTime, NaiveDate, Utc};
use linker::{KnownProject, Link, Linker, Target};
use mh_core::{CompanyId, Role};
use mh_db::{Membership, Tx};
use package::{Expense, Invoice, Package, Partner, Project, SaleOrder};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use uuid::Uuid;

pub use mh_sales::SalesError as OdooError;

fn require_admin(m: &Membership) -> Result<(), OdooError> {
    if m.roles.contains(&Role::Admin) {
        Ok(())
    } else {
        Err(OdooError::Forbidden)
    }
}

fn require_history(m: &Membership) -> Result<(), OdooError> {
    if m.has_any_role(&[Role::Accounting, Role::Billing]) {
        Ok(())
    } else {
        Err(OdooError::Forbidden)
    }
}

const SKIP: &str = "SE OMITE: ";

fn oref(model: &str, id: i64) -> String {
    format!("{model}:{id}")
}

// ---------------------------------------------------------------------
// Revisiones por registro (las mismas al preparar y al confirmar)
// ---------------------------------------------------------------------

struct Ctx {
    partners_in_package: HashSet<i64>,
    partners_in_nexus: HashSet<i64>,
}

impl Ctx {
    fn partner_known(&self, id: i64) -> bool {
        self.partners_in_package.contains(&id) || self.partners_in_nexus.contains(&id)
    }
}

fn is_order_folio(s: &str) -> bool {
    s.len() >= 6 && s.starts_with('S') && s[1..].bytes().all(|b| b.is_ascii_digit())
}

fn check_partner(p: &Partner, used_as: (bool, bool)) -> Vec<String> {
    let mut v = Vec::new();
    if p.name.trim().is_empty() {
        v.push(format!("{SKIP}sin nombre"));
    }
    if let Some(vat) = &p.vat {
        if !mh_core::rfc::is_valid_rfc(&vat.trim().to_uppercase()) {
            v.push("RFC inválido: se importa sin RFC".into());
        }
    }
    if let Some(z) = &p.zip {
        if !(z.len() == 5 && z.bytes().all(|b| b.is_ascii_digit())) {
            v.push("CP inválido: se importa sin CP".into());
        }
    }
    if !(p.customer || p.supplier || used_as.0 || used_as.1) {
        v.push(format!(
            "{SKIP}no es cliente ni proveedor y ningún documento lo usa"
        ));
    }
    v
}

fn check_lines_budget(p: &Project) -> Vec<String> {
    let mut v = Vec::new();
    for (i, l) in p.lines.iter().enumerate() {
        if l.description.trim().is_empty()
            || package::money(&l.quantity, 6).is_err()
            || package::money(&l.unit_cost, 6).is_err()
        {
            v.push(format!("partida {} inválida: se omite", i + 1));
        }
    }
    v
}

fn check_project(p: &Project) -> Vec<String> {
    let mut v = Vec::new();
    if p.name.trim().is_empty() {
        v.push(format!("{SKIP}sin nombre"));
    }
    if p.active && p.sale_order_odoo_id.is_none() {
        v.push(
            "sin orden de venta en Odoo: queda en borrador salvo que una orden la enlace".into(),
        );
    }
    v.extend(check_lines_budget(p));
    v
}

fn order_status(state: &str) -> Option<&'static str> {
    Some(match state {
        "draft" => "quotation",
        "sent" => "quotation_sent",
        "sale" | "done" => "sale_order",
        "cancel" => "cancelled",
        _ => return None,
    })
}

fn check_order(o: &SaleOrder, c: &Ctx) -> Vec<String> {
    let mut v = Vec::new();
    if !is_order_folio(&o.name) {
        v.push("el folio no es S00xxx: se asigna uno nuevo".into());
    }
    if !c.partner_known(o.partner_odoo_id) {
        v.push(format!(
            "{SKIP}el cliente no viene en el paquete ni existe en Nexus"
        ));
    }
    if !["MXN", "USD"].contains(&o.currency.as_str()) {
        v.push(format!("{SKIP}moneda {} no soportada", o.currency));
    }
    if order_status(&o.state).is_none() {
        v.push(format!("{SKIP}estado {} desconocido", o.state));
    }
    for (i, l) in o.lines.iter().enumerate() {
        let q = package::money(&l.quantity, 6);
        if l.description.trim().is_empty()
            || q.is_err()
            || q.is_ok_and(|q| q.is_zero())
            || package::money(&l.unit_price, 6).is_err()
            || package::tax_rate(&l.tax_rate).is_err()
        {
            v.push(format!(
                "{SKIP}partida {} inválida (cantidad, precio o IVA)",
                i + 1
            ));
        }
    }
    v
}

fn parse_uuid(s: &Option<String>) -> Option<Uuid> {
    s.as_deref().and_then(|u| Uuid::from_str(u.trim()).ok())
}

fn check_invoice(i: &Invoice, c: &Ctx) -> Vec<String> {
    let mut v = Vec::new();
    if !["out_invoice", "out_refund", "in_invoice", "in_refund"].contains(&i.move_type.as_str()) {
        v.push(format!(
            "{SKIP}tipo {} no es factura ni nota de crédito",
            i.move_type
        ));
    }
    if !["posted", "cancel"].contains(&i.state.as_str()) {
        v.push(format!(
            "{SKIP}en estado {} (solo publicadas o canceladas)",
            i.state
        ));
    }
    if !c.partner_known(i.partner_odoo_id) {
        v.push(format!(
            "{SKIP}el contacto no viene en el paquete ni existe en Nexus"
        ));
    }
    if !["MXN", "USD"].contains(&i.currency.as_str()) {
        v.push(format!("{SKIP}moneda {} no soportada", i.currency));
    }
    if i.name.trim().is_empty() {
        v.push(format!("{SKIP}sin folio"));
    }
    let amounts: Result<Vec<Decimal>, String> = [
        &i.amount_untaxed,
        &i.amount_tax,
        &i.amount_total,
        &i.amount_residual,
    ]
    .iter()
    .map(|a| package::money(a, 2))
    .collect();
    match amounts {
        Err(e) => v.push(format!("{SKIP}{e}")),
        Ok(a) if a[3] > a[2] => v.push(format!("{SKIP}saldo mayor que el total")),
        Ok(_) => {}
    }
    if ![
        "not_paid",
        "in_payment",
        "paid",
        "partial",
        "reversed",
        "invoicing_legacy",
    ]
    .contains(&i.payment_state.as_str())
    {
        v.push(format!(
            "{SKIP}estado de pago {} desconocido",
            i.payment_state
        ));
    }
    match &i.cfdi_uuid {
        None => v.push("sin UUID del SAT: se archiva sin él".into()),
        Some(_) if parse_uuid(&i.cfdi_uuid).is_none() => {
            v.push("UUID del SAT inválido: se archiva sin él".into())
        }
        _ => {}
    }
    v
}

fn check_expense(e: &Expense) -> Vec<String> {
    let mut v = Vec::new();
    if e.name.trim().is_empty() {
        v.push(format!("{SKIP}sin descripción"));
    }
    if package::money(&e.total_amount, 2).is_err() {
        v.push(format!("{SKIP}importe inválido"));
    }
    if !["MXN", "USD"].contains(&e.currency.as_str()) {
        v.push(format!("{SKIP}moneda {} no soportada", e.currency));
    }
    v
}

fn blocked(problems: &[String]) -> bool {
    problems.iter().any(|p| p.starts_with(SKIP))
}

fn usage(p: &Package) -> HashMap<i64, (bool, bool)> {
    let mut u: HashMap<i64, (bool, bool)> = HashMap::new();
    for o in &p.sale_orders {
        u.entry(o.partner_odoo_id).or_default().0 = true;
    }
    for i in &p.invoices {
        let e = u.entry(i.partner_odoo_id).or_default();
        if i.move_type.starts_with("out_") {
            e.0 = true;
        } else {
            e.1 = true;
        }
    }
    u
}

// ---------------------------------------------------------------------
// Preparación
// ---------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Batch {
    pub id: Uuid,
    pub status: String,
    pub exported_at: Option<DateTime<Utc>>,
    pub counts: Value,
    pub result: Option<Value>,
    pub created_at: DateTime<Utc>,
    pub committed_at: Option<DateTime<Utc>>,
}

/// (modelo, id de Odoo, etiqueta, payload, problemas, enlace propuesto)
type StagedRow<'a> = (&'a str, i64, String, Value, Vec<String>, Option<Link>);
/// (id de Odoo, payload, problemas, obra del paquete, obra de Nexus)
type PendingRow = (i64, Value, Vec<String>, Option<i64>, Option<Uuid>);

const BATCH: &str =
    "SELECT id, status, exported_at, counts, result, created_at, committed_at FROM mh.odoo_batches";

async fn existing_projects(tx: &mut Tx) -> Result<Vec<KnownProject>, OdooError> {
    let rows: Vec<(Uuid, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT p.id, p.name, p.odoo_ref, s.folio FROM mh.projects p \
         LEFT JOIN mh.sales_orders s ON s.company_id = p.company_id AND s.id = p.sales_order_id",
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, odoo_ref, folio)| KnownProject {
            target: Target::Existing(id),
            name,
            odoo_id: odoo_ref.and_then(|r| {
                r.strip_prefix("project.project:")
                    .and_then(|n| n.parse().ok())
            }),
            order_odoo_id: None,
            order_folio: folio,
        })
        .collect())
}

async fn partners_in_nexus(tx: &mut Tx) -> Result<HashSet<i64>, OdooError> {
    let refs: Vec<(String,)> =
        sqlx::query_as("SELECT odoo_ref FROM mh.parties WHERE odoo_ref LIKE 'res.partner:%'")
            .fetch_all(&mut **tx)
            .await?;
    Ok(refs
        .into_iter()
        .filter_map(|(r,)| r.strip_prefix("res.partner:").and_then(|n| n.parse().ok()))
        .collect())
}

fn link_cols(
    l: Option<Link>,
) -> (
    Option<i64>,
    Option<Uuid>,
    Option<&'static str>,
    Option<&'static str>,
) {
    match l {
        None => (None, None, None, None),
        Some(Link {
            target,
            method,
            confidence,
        }) => match target {
            Target::Staged(id) => (Some(id), None, Some(method), Some(confidence)),
            Target::Existing(id) => (None, Some(id), Some(method), Some(confidence)),
        },
    }
}

pub async fn stage(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    bytes: &[u8],
) -> Result<Batch, OdooError> {
    require_admin(m)?;
    if bytes.len() > package::MAX_PACKAGE_BYTES {
        return Err(OdooError::Invalid(
            "paquete demasiado grande (máx. 20 MB)".into(),
        ));
    }
    let p: Package = serde_json::from_slice(bytes)
        .map_err(|e| OdooError::Invalid(format!("paquete inválido: {e}")))?;
    package::validate(&p).map_err(OdooError::Invalid)?;
    let (rfc,): (String,) = sqlx::query_as("SELECT rfc::text FROM mh.companies WHERE id = $1")
        .bind(company.0)
        .fetch_one(&mut **tx)
        .await?;
    if !rfc.eq_ignore_ascii_case(p.company_vat.trim()) {
        return Err(OdooError::Invalid(format!(
            "el paquete es de otra razón social (RFC {}); cambia a esa empresa para importarlo",
            p.company_vat
        )));
    }
    let counts = json!({
        "partners": p.partners.len(), "projects": p.projects.len(),
        "sale_orders": p.sale_orders.len(), "invoices": p.invoices.len(), "expenses": p.expenses.len(),
    });
    let (batch_id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO mh.odoo_batches (company_id, package_sha256, exported_at, counts, created_by) \
         VALUES ($1, $2, $3, $4, mh.current_user_id()) RETURNING id",
    )
    .bind(company.0)
    .bind(Sha256::digest(bytes).to_vec())
    .bind(p.exported_at)
    .bind(&counts)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| match OdooError::from(e) {
        OdooError::Conflict(_) => {
            OdooError::Conflict("este paquete ya está preparado o importado".into())
        }
        other => other,
    })?;

    let ctx = Ctx {
        partners_in_package: p.partners.iter().map(|x| x.odoo_id).collect(),
        partners_in_nexus: partners_in_nexus(tx).await?,
    };
    let mut known: Vec<KnownProject> = p
        .projects
        .iter()
        .map(|x| KnownProject {
            target: Target::Staged(x.odoo_id),
            name: x.name.clone(),
            odoo_id: Some(x.odoo_id),
            order_odoo_id: x.sale_order_odoo_id,
            order_folio: None,
        })
        .collect();
    known.extend(existing_projects(tx).await?);
    let folios: HashMap<String, i64> = p
        .sale_orders
        .iter()
        .map(|o| (o.name.clone(), o.odoo_id))
        .collect();
    let linker = Linker::new(known, folios);
    let used = usage(&p);

    let mut rows: Vec<StagedRow> = Vec::new();
    for x in &p.partners {
        let pr = check_partner(x, used.get(&x.odoo_id).copied().unwrap_or_default());
        rows.push(("partner", x.odoo_id, x.name.clone(), json!(x), pr, None));
    }
    for x in &p.projects {
        rows.push((
            "project",
            x.odoo_id,
            x.name.clone(),
            json!(x),
            check_project(x),
            None,
        ));
    }
    for x in &p.sale_orders {
        let l = linker.link(
            x.project_odoo_id,
            (Some(x.odoo_id), Some(x.name.as_str())),
            x.project_name.as_deref(),
        );
        let label = format!("{} · {}", x.name, x.project_name.as_deref().unwrap_or(""));
        rows.push((
            "sale_order",
            x.odoo_id,
            label,
            json!(x),
            check_order(x, &ctx),
            l,
        ));
    }
    for x in &p.invoices {
        let folio = x
            .invoice_origin
            .as_deref()
            .and_then(package::find_order_folio);
        let l = linker.link(
            x.project_odoo_id,
            (None, folio.as_deref()),
            x.project_name.as_deref(),
        );
        rows.push((
            "invoice",
            x.odoo_id,
            x.name.clone(),
            json!(x),
            check_invoice(x, &ctx),
            l,
        ));
    }
    for x in &p.expenses {
        let l = linker.link(x.project_odoo_id, (None, None), x.project_name.as_deref());
        rows.push((
            "expense",
            x.odoo_id,
            x.name.clone(),
            json!(x),
            check_expense(x),
            l,
        ));
    }
    for (model, odoo_id, label, payload, problems, link) in rows {
        let (lo, le, method, conf) = link_cols(link);
        sqlx::query(
            "INSERT INTO mh.odoo_records (company_id, batch_id, model, odoo_id, label, payload, problems, \
               link_project_odoo_id, link_project_id, link_method, link_confidence) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(company.0)
        .bind(batch_id)
        .bind(model)
        .bind(odoo_id)
        .bind(label.chars().take(300).collect::<String>())
        .bind(payload)
        .bind(&problems)
        .bind(lo)
        .bind(le)
        .bind(method)
        .bind(conf)
        .execute(&mut **tx)
        .await?;
    }
    get_batch(tx, m, batch_id).await
}

pub async fn list_batches(tx: &mut Tx, m: &Membership) -> Result<Vec<Batch>, OdooError> {
    require_admin(m)?;
    Ok(
        sqlx::query_as(&format!("{BATCH} ORDER BY created_at DESC LIMIT 100"))
            .fetch_all(&mut **tx)
            .await?,
    )
}

pub async fn get_batch(tx: &mut Tx, m: &Membership, id: Uuid) -> Result<Batch, OdooError> {
    require_admin(m)?;
    sqlx::query_as(&format!("{BATCH} WHERE id = $1"))
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(OdooError::NotFound)
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Record {
    pub model: String,
    pub odoo_id: i64,
    pub label: String,
    pub problems: Vec<String>,
    pub skipped: bool,
    pub link_project_odoo_id: Option<i64>,
    pub link_project_id: Option<Uuid>,
    /// Nombre de la obra enlazada (del paquete o de Nexus).
    pub link_project_name: Option<String>,
    pub link_method: Option<String>,
    pub link_confidence: Option<String>,
    pub outcome: Option<String>,
    pub target_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
pub struct RecordFilter {
    pub model: Option<String>,
    #[serde(default)]
    pub only_problems: bool,
    #[serde(default)]
    pub offset: i64,
}

pub async fn records(
    tx: &mut Tx,
    m: &Membership,
    batch: Uuid,
    f: RecordFilter,
) -> Result<Vec<Record>, OdooError> {
    require_admin(m)?;
    Ok(sqlx::query_as(
        "SELECT r.model, r.odoo_id, r.label, r.problems, \
                EXISTS (SELECT 1 FROM unnest(r.problems) x WHERE x LIKE 'SE OMITE: %') AS skipped, \
                r.link_project_odoo_id, r.link_project_id, \
                coalesce(sp.label, np.name) AS link_project_name, \
                r.link_method, r.link_confidence, r.outcome, r.target_id \
         FROM mh.odoo_records r \
         LEFT JOIN mh.odoo_records sp ON sp.company_id = r.company_id AND sp.batch_id = r.batch_id \
              AND sp.model = 'project' AND sp.odoo_id = r.link_project_odoo_id \
         LEFT JOIN mh.projects np ON np.company_id = r.company_id AND np.id = r.link_project_id \
         WHERE r.batch_id = $1 AND ($2::text IS NULL OR r.model = $2) \
           AND (NOT $3 OR cardinality(r.problems) > 0) \
         ORDER BY CASE r.model WHEN 'partner' THEN 1 WHEN 'project' THEN 2 WHEN 'sale_order' THEN 3 \
                  WHEN 'invoice' THEN 4 ELSE 5 END, r.odoo_id \
         LIMIT 500 OFFSET $4",
    )
    .bind(batch)
    .bind(f.model)
    .bind(f.only_problems)
    .bind(f.offset.max(0))
    .fetch_all(&mut **tx)
    .await?)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetLink {
    pub model: String,
    pub odoo_id: i64,
    /// Obra del paquete (id de Odoo).
    pub project_odoo_id: Option<i64>,
    /// Obra existente en Nexus.
    pub project_id: Option<Uuid>,
}

pub async fn set_link(
    tx: &mut Tx,
    m: &Membership,
    batch: Uuid,
    s: SetLink,
) -> Result<(), OdooError> {
    require_admin(m)?;
    if !["sale_order", "invoice", "expense"].contains(&s.model.as_str()) {
        return Err(OdooError::Invalid(
            "solo órdenes, facturas y gastos se enlazan a obra".into(),
        ));
    }
    if s.project_odoo_id.is_some() && s.project_id.is_some() {
        return Err(OdooError::Invalid("elige una sola obra".into()));
    }
    if let Some(pid) = s.project_odoo_id {
        let (ok,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM mh.odoo_records WHERE batch_id = $1 AND model = 'project' AND odoo_id = $2)",
        )
        .bind(batch)
        .bind(pid)
        .fetch_one(&mut **tx)
        .await?;
        if !ok {
            return Err(OdooError::Invalid("esa obra no viene en el paquete".into()));
        }
    }
    let manual = (s.project_odoo_id.is_some() || s.project_id.is_some()).then_some("manual");
    let n = sqlx::query(
        "UPDATE mh.odoo_records SET link_project_odoo_id = $4, link_project_id = $5, \
           link_method = $6, link_confidence = NULL \
         WHERE batch_id = $1 AND model = $2 AND odoo_id = $3",
    )
    .bind(batch)
    .bind(&s.model)
    .bind(s.odoo_id)
    .bind(s.project_odoo_id)
    .bind(s.project_id)
    .bind(manual)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(OdooError::NotFound);
    }
    Ok(())
}

pub async fn discard(tx: &mut Tx, m: &Membership, batch: Uuid) -> Result<Batch, OdooError> {
    require_admin(m)?;
    let n = sqlx::query(
        "UPDATE mh.odoo_batches SET status = 'discarded' WHERE id = $1 AND status = 'staged'",
    )
    .bind(batch)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(OdooError::Conflict("el lote no está en preparación".into()));
    }
    get_batch(tx, m, batch).await
}

// ---------------------------------------------------------------------
// Confirmación
// ---------------------------------------------------------------------

struct Row {
    odoo_id: i64,
    payload: Value,
    problems: Vec<String>,
    link_odoo: Option<i64>,
    link_existing: Option<Uuid>,
}

#[derive(Default, Serialize)]
struct Tally {
    created: u32,
    existing: u32,
    skipped: u32,
}

async fn rows(tx: &mut Tx, batch: Uuid, model: &str) -> Result<Vec<Row>, OdooError> {
    let r: Vec<PendingRow> = sqlx::query_as(
        "SELECT odoo_id, payload, problems, link_project_odoo_id, link_project_id FROM mh.odoo_records \
         WHERE batch_id = $1 AND model = $2 ORDER BY odoo_id",
    )
    .bind(batch)
    .bind(model)
    .fetch_all(&mut **tx)
    .await?;
    Ok(r.into_iter()
        .map(
            |(odoo_id, payload, problems, link_odoo, link_existing)| Row {
                odoo_id,
                payload,
                problems,
                link_odoo,
                link_existing,
            },
        )
        .collect())
}

fn decode<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T, OdooError> {
    serde_json::from_value(v.clone())
        .map_err(|_| OdooError::Invalid("registro dañado en el lote".into()))
}

#[allow(clippy::too_many_arguments)]
async fn mark(
    tx: &mut Tx,
    batch: Uuid,
    model: &str,
    odoo_id: i64,
    outcome: &str,
    target: Option<Uuid>,
    extra: Option<String>,
    t: &mut Tally,
) -> Result<(), OdooError> {
    match outcome {
        "created" => t.created += 1,
        "existing" => t.existing += 1,
        _ => t.skipped += 1,
    }
    sqlx::query(
        "UPDATE mh.odoo_records SET outcome = $4, target_id = $5, \
           problems = CASE WHEN $6::text IS NULL THEN problems ELSE array_append(problems, $6) END \
         WHERE batch_id = $1 AND model = $2 AND odoo_id = $3",
    )
    .bind(batch)
    .bind(model)
    .bind(odoo_id)
    .bind(outcome)
    .bind(target)
    .bind(extra)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn find_ref(tx: &mut Tx, table: &str, r: &str) -> Result<Option<Uuid>, OdooError> {
    // `table` es una constante interna, nunca dato del usuario.
    Ok(
        sqlx::query_as::<_, (Uuid,)>(&format!("SELECT id FROM mh.{table} WHERE odoo_ref = $1"))
            .bind(r)
            .fetch_optional(&mut **tx)
            .await?
            .map(|x| x.0),
    )
}

fn stage_of(name: Option<&str>) -> &'static str {
    let n = linker::normalize(name.unwrap_or(""));
    let walmart = n.contains("wm") || n.contains("walmart");
    if n.contains("cancel") {
        "cancelados"
    } else if n.contains("terminad") || n.contains("cerrad") {
        if walmart {
            "terminadas_walmart"
        } else {
            "terminadas_mh"
        }
    } else if walmart {
        "wm_activas"
    } else {
        "mh"
    }
}

pub async fn commit(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    batch: Uuid,
) -> Result<Batch, OdooError> {
    require_admin(m)?;
    let st: Option<(String,)> =
        sqlx::query_as("SELECT status FROM mh.odoo_batches WHERE id = $1 FOR UPDATE")
            .bind(batch)
            .fetch_optional(&mut **tx)
            .await?;
    match st {
        None => return Err(OdooError::NotFound),
        Some((s,)) if s != "staged" => {
            return Err(OdooError::Conflict(format!("el lote ya está {s}")))
        }
        _ => {}
    }
    let c = company.0;

    // --- Clientes y proveedores ---
    let orders = rows(tx, batch, "sale_order").await?;
    let invoices = rows(tx, batch, "invoice").await?;
    let mut used: HashMap<i64, (bool, bool)> = HashMap::new();
    for r in &orders {
        let o: SaleOrder = decode(&r.payload)?;
        used.entry(o.partner_odoo_id).or_default().0 = true;
    }
    for r in &invoices {
        let i: Invoice = decode(&r.payload)?;
        let e = used.entry(i.partner_odoo_id).or_default();
        if i.move_type.starts_with("out_") {
            e.0 = true;
        } else {
            e.1 = true;
        }
    }
    let mut partners: HashMap<i64, Uuid> = HashMap::new();
    let mut tp = Tally::default();
    for r in rows(tx, batch, "partner").await? {
        let p: Partner = decode(&r.payload)?;
        let key = oref("res.partner", p.odoo_id);
        if let Some(id) = find_ref(tx, "parties", &key).await? {
            partners.insert(p.odoo_id, id);
            mark(
                tx,
                batch,
                "partner",
                r.odoo_id,
                "existing",
                Some(id),
                None,
                &mut tp,
            )
            .await?;
            continue;
        }
        if blocked(&r.problems) {
            mark(
                tx, batch, "partner", r.odoo_id, "skipped", None, None, &mut tp,
            )
            .await?;
            continue;
        }
        let u = used.get(&p.odoo_id).copied().unwrap_or_default();
        let rfc = p
            .vat
            .as_deref()
            .map(|v| v.trim().to_uppercase())
            .filter(|v| mh_core::rfc::is_valid_rfc(v));
        let regime = p
            .fiscal_regime
            .filter(|r| r.len() == 3 && r.bytes().all(|b| b.is_ascii_digit()));
        let zip = p
            .zip
            .filter(|z| z.len() == 5 && z.bytes().all(|b| b.is_ascii_digit()));
        let (id,): (Uuid,) = sqlx::query_as(
            "INSERT INTO mh.parties (company_id, is_customer, is_supplier, legal_name, rfc, tax_regime, \
               postal_code, odoo_ref) VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id",
        )
        .bind(c)
        .bind(p.customer || u.0)
        .bind(p.supplier || u.1)
        .bind(p.name.trim())
        .bind(rfc)
        .bind(regime)
        .bind(zip)
        .bind(&key)
        .fetch_one(&mut **tx)
        .await?;
        partners.insert(p.odoo_id, id);
        mark(
            tx,
            batch,
            "partner",
            r.odoo_id,
            "created",
            Some(id),
            None,
            &mut tp,
        )
        .await?;
    }
    // Contactos que ya estaban en Nexus por un lote anterior.
    for oid in used.keys() {
        if let std::collections::hash_map::Entry::Vacant(e) = partners.entry(*oid) {
            if let Some(id) = find_ref(tx, "parties", &oref("res.partner", *oid)).await? {
                e.insert(id);
            }
        }
    }

    // --- Órdenes de venta ---
    let mut so: HashMap<i64, (Uuid, String, String)> = HashMap::new(); // odoo_id → (id, folio, status)
    let mut so_links: HashMap<i64, Option<i64>> = HashMap::new(); // orden → obra del paquete
    let mut max_folio: i64 = 0;
    let mut to = Tally::default();
    for r in &orders {
        let o: SaleOrder = decode(&r.payload)?;
        so_links.insert(o.odoo_id, r.link_odoo);
        let key = oref("sale.order", o.odoo_id);
        if let Some(id) = find_ref(tx, "sales_orders", &key).await? {
            let (folio, status): (String, String) =
                sqlx::query_as("SELECT folio, status FROM mh.sales_orders WHERE id = $1")
                    .bind(id)
                    .fetch_one(&mut **tx)
                    .await?;
            so.insert(o.odoo_id, (id, folio, status));
            mark(
                tx,
                batch,
                "sale_order",
                r.odoo_id,
                "existing",
                Some(id),
                None,
                &mut to,
            )
            .await?;
            continue;
        }
        let Some(&customer) = partners.get(&o.partner_odoo_id) else {
            mark(
                tx,
                batch,
                "sale_order",
                r.odoo_id,
                "skipped",
                None,
                None,
                &mut to,
            )
            .await?;
            continue;
        };
        if blocked(&r.problems) {
            mark(
                tx,
                batch,
                "sale_order",
                r.odoo_id,
                "skipped",
                None,
                None,
                &mut to,
            )
            .await?;
            continue;
        }
        let mut folio = is_order_folio(&o.name).then(|| o.name.clone());
        let mut note = None;
        if let Some(f) = &folio {
            let (taken,): (bool,) =
                sqlx::query_as("SELECT EXISTS (SELECT 1 FROM mh.sales_orders WHERE folio = $1)")
                    .bind(f)
                    .fetch_one(&mut **tx)
                    .await?;
            if taken {
                note = Some(format!(
                    "el folio {f} ya lo usa otra orden en Nexus: se asignó uno nuevo"
                ));
                folio = None;
            } else if let Ok(n) = f[1..].parse::<i64>() {
                max_folio = max_folio.max(n);
            }
        }
        let obra = o
            .project_name
            .clone()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| o.name.clone());
        let (id, folio): (Uuid, String) = sqlx::query_as(
            "INSERT INTO mh.sales_orders (company_id, folio, customer_id, nombre_proyecto_obra, \
               folio_oc_cliente, currency_id, odoo_ref) VALUES ($1, $2, $3, $4, $5, $6, $7) \
             RETURNING id, folio",
        )
        .bind(c)
        .bind(folio)
        .bind(customer)
        .bind(obra.trim())
        .bind(
            o.client_order_ref
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        )
        .bind(&o.currency)
        .bind(&key)
        .fetch_one(&mut **tx)
        .await?;
        for (n, l) in o.lines.iter().enumerate() {
            sqlx::query(
                "INSERT INTO mh.sales_order_lines (company_id, order_id, sequence, description, unit, \
                   quantity, unit_price, tax_rate) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(c)
            .bind(id)
            .bind(i32::try_from((n + 1) * 10).unwrap_or(i32::MAX))
            .bind(l.description.trim().chars().take(2000).collect::<String>())
            .bind(l.unit.as_deref().unwrap_or("servicio"))
            .bind(package::money(&l.quantity, 6).map_err(OdooError::Invalid)?)
            .bind(package::money(&l.unit_price, 6).map_err(OdooError::Invalid)?)
            .bind(package::tax_rate(&l.tax_rate).map_err(OdooError::Invalid)?)
            .execute(&mut **tx)
            .await?;
        }
        let want = order_status(&o.state).unwrap_or("quotation");
        let mut status = "quotation".to_string();
        if want != "quotation" {
            let (untaxed,): (Decimal,) =
                sqlx::query_as("SELECT amount_untaxed FROM mh.sales_orders WHERE id = $1")
                    .bind(id)
                    .fetch_one(&mut **tx)
                    .await?;
            if want == "sale_order" && untaxed <= Decimal::ZERO {
                note = Some("orden sin importe: queda como cotización".into());
            } else {
                sqlx::query("UPDATE mh.sales_orders SET status = $2 WHERE id = $1")
                    .bind(id)
                    .bind(want)
                    .execute(&mut **tx)
                    .await?;
                status = want.to_string();
            }
        }
        so.insert(o.odoo_id, (id, folio, status));
        mark(
            tx,
            batch,
            "sale_order",
            r.odoo_id,
            "created",
            Some(id),
            note,
            &mut to,
        )
        .await?;
    }
    if max_folio > 0 {
        sqlx::query(
            "INSERT INTO mh.company_sequences (company_id, series, next_value) VALUES ($1, 'S', $2) \
             ON CONFLICT (company_id, series) DO UPDATE \
               SET next_value = greatest(mh.company_sequences.next_value, EXCLUDED.next_value)",
        )
        .bind(c)
        .bind(max_folio + 1)
        .execute(&mut **tx)
        .await?;
    }

    // --- Obras y Explosión de Insumos ---
    let mut projects: HashMap<i64, Uuid> = HashMap::new();
    let mut tj = Tally::default();
    for r in rows(tx, batch, "project").await? {
        let p: Project = decode(&r.payload)?;
        let key = oref("project.project", p.odoo_id);
        if let Some(id) = find_ref(tx, "projects", &key).await? {
            projects.insert(p.odoo_id, id);
            mark(
                tx,
                batch,
                "project",
                r.odoo_id,
                "existing",
                Some(id),
                None,
                &mut tj,
            )
            .await?;
            continue;
        }
        if blocked(&r.problems) {
            mark(
                tx, batch, "project", r.odoo_id, "skipped", None, None, &mut tj,
            )
            .await?;
            continue;
        }
        // Orden: la del propio proyecto en Odoo o una orden enlazada a él.
        let order = p
            .sale_order_odoo_id
            .and_then(|o| so.get(&o))
            .or_else(|| {
                so_links
                    .iter()
                    .filter(|(_, l)| **l == Some(p.odoo_id))
                    .filter_map(|(o, _)| so.get(o))
                    .find(|x| x.2 != "cancelled")
            })
            .cloned();
        let (status, order_id, note) = match (&order, p.active) {
            (Some((id, _, st)), true) if st != "cancelled" => ("active", Some(*id), None),
            (Some((id, _, _)), _) => ("closed", Some(*id), None),
            (None, true) => (
                "draft",
                None,
                Some("activa en Odoo pero sin orden de venta: queda en borrador".to_string()),
            ),
            (None, false) => ("closed", None, None),
        };
        let (id,): (Uuid,) = sqlx::query_as(
            "INSERT INTO mh.projects (company_id, name, stage, status, sales_order_id, odoo_ref) \
             VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
        )
        .bind(c)
        .bind(p.name.trim())
        .bind(stage_of(p.stage.as_deref()))
        .bind(status)
        .bind(order_id)
        .bind(&key)
        .fetch_one(&mut **tx)
        .await?;
        for (n, l) in p.lines.iter().enumerate() {
            let (Ok(q), Ok(u)) = (
                package::money(&l.quantity, 6),
                package::money(&l.unit_cost, 6),
            ) else {
                continue;
            };
            if l.description.trim().is_empty() {
                continue;
            }
            sqlx::query(
                "INSERT INTO mh.project_budget_lines (company_id, project_id, sequence, description, unit, \
                   quantity, unit_cost) VALUES ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind(c)
            .bind(id)
            .bind(l.sequence.unwrap_or(i32::try_from((n + 1) * 10).unwrap_or(i32::MAX)))
            .bind(l.description.trim())
            .bind(l.unit.as_deref().unwrap_or("pza"))
            .bind(q)
            .bind(u)
            .execute(&mut **tx)
            .await?;
        }
        projects.insert(p.odoo_id, id);
        mark(
            tx,
            batch,
            "project",
            r.odoo_id,
            "created",
            Some(id),
            note,
            &mut tj,
        )
        .await?;
    }
    let resolve = |r: &Row| -> Option<Uuid> {
        r.link_existing
            .or_else(|| r.link_odoo.and_then(|o| projects.get(&o).copied()))
    };

    // --- Facturas históricas ---
    let mut ti = Tally::default();
    for r in &invoices {
        let i: Invoice = decode(&r.payload)?;
        let key = oref("account.move", i.odoo_id);
        if let Some(id) = find_ref(tx, "historical_invoices", &key).await? {
            mark(
                tx,
                batch,
                "invoice",
                r.odoo_id,
                "existing",
                Some(id),
                None,
                &mut ti,
            )
            .await?;
            continue;
        }
        let Some(&partner) = partners.get(&i.partner_odoo_id) else {
            mark(
                tx, batch, "invoice", r.odoo_id, "skipped", None, None, &mut ti,
            )
            .await?;
            continue;
        };
        if blocked(&r.problems) {
            mark(
                tx, batch, "invoice", r.odoo_id, "skipped", None, None, &mut ti,
            )
            .await?;
            continue;
        }
        let folio = i
            .invoice_origin
            .as_deref()
            .and_then(package::find_order_folio);
        let order_id = match folio {
            None => None,
            Some(f) => match so.values().find(|x| x.1 == f) {
                Some(x) => Some(x.0),
                None => {
                    sqlx::query_as::<_, (Uuid,)>("SELECT id FROM mh.sales_orders WHERE folio = $1")
                        .bind(&f)
                        .fetch_optional(&mut **tx)
                        .await?
                        .map(|x| x.0)
                }
            },
        };
        let mut uuid = parse_uuid(&i.cfdi_uuid);
        let mut note = None;
        let direction = if i.move_type.starts_with("out_") {
            "issued"
        } else {
            "received"
        };
        if let Some(u) = uuid {
            let (dup,): (bool,) = sqlx::query_as(
                "SELECT EXISTS (SELECT 1 FROM mh.historical_invoices WHERE direction = $1 AND cfdi_uuid = $2)",
            )
            .bind(direction)
            .bind(u)
            .fetch_one(&mut **tx)
            .await?;
            if dup {
                note = Some(format!(
                    "UUID {u} repetido en otra factura: se archivó sin él"
                ));
                uuid = None;
            }
        }
        let usage = i.cfdi_usage.filter(|u| {
            let b = u.as_bytes();
            (b.len() == 3 && b[0].is_ascii_uppercase() && b[1..].iter().all(u8::is_ascii_digit))
                || ["CP01", "CN01"].contains(&u.as_str())
        });
        let amt = |s: &str| package::money(s, 2).map_err(OdooError::Invalid);
        let (id,): (Uuid,) = sqlx::query_as(
            "INSERT INTO mh.historical_invoices (company_id, odoo_ref, direction, move_type, name, state, \
               cfdi_uuid, cfdi_usage, partner_id, sales_order_id, project_id, invoice_date, currency_id, \
               amount_untaxed, amount_tax, amount_total, amount_residual, payment_state, batch_id) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19) RETURNING id",
        )
        .bind(c)
        .bind(&key)
        .bind(direction)
        .bind(&i.move_type)
        .bind(i.name.trim())
        .bind(&i.state)
        .bind(uuid)
        .bind(usage)
        .bind(partner)
        .bind(order_id)
        .bind(resolve(r))
        .bind(i.invoice_date)
        .bind(&i.currency)
        .bind(amt(&i.amount_untaxed)?)
        .bind(amt(&i.amount_tax)?)
        .bind(amt(&i.amount_total)?)
        .bind(amt(&i.amount_residual)?)
        .bind(&i.payment_state)
        .bind(batch)
        .fetch_one(&mut **tx)
        .await?;
        mark(
            tx,
            batch,
            "invoice",
            r.odoo_id,
            "created",
            Some(id),
            note,
            &mut ti,
        )
        .await?;
    }

    // --- Gastos históricos ---
    let mut te = Tally::default();
    for r in rows(tx, batch, "expense").await? {
        let e: Expense = decode(&r.payload)?;
        let key = oref("hr.expense", e.odoo_id);
        if let Some(id) = find_ref(tx, "historical_expenses", &key).await? {
            mark(
                tx,
                batch,
                "expense",
                r.odoo_id,
                "existing",
                Some(id),
                None,
                &mut te,
            )
            .await?;
            continue;
        }
        if blocked(&r.problems) {
            mark(
                tx, batch, "expense", r.odoo_id, "skipped", None, None, &mut te,
            )
            .await?;
            continue;
        }
        let (id,): (Uuid,) = sqlx::query_as(
            "INSERT INTO mh.historical_expenses (company_id, odoo_ref, description, employee_name, \
               expense_date, currency_id, amount_total, state, project_id, batch_id) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING id",
        )
        .bind(c)
        .bind(&key)
        .bind(e.name.trim().chars().take(500).collect::<String>())
        .bind(e.employee.map(|s| s.chars().take(200).collect::<String>()))
        .bind(e.date)
        .bind(&e.currency)
        .bind(package::money(&e.total_amount, 2).map_err(OdooError::Invalid)?)
        .bind(e.state.chars().take(30).collect::<String>())
        .bind(resolve(&r))
        .bind(batch)
        .fetch_one(&mut **tx)
        .await?;
        mark(
            tx,
            batch,
            "expense",
            r.odoo_id,
            "created",
            Some(id),
            None,
            &mut te,
        )
        .await?;
    }

    let result = json!({
        "partners": tp, "sale_orders": to, "projects": tj, "invoices": ti, "expenses": te,
    });
    sqlx::query(
        "UPDATE mh.odoo_batches SET status = 'committed', result = $2, committed_by = mh.current_user_id(), \
           committed_at = now() WHERE id = $1",
    )
    .bind(batch)
    .bind(&result)
    .execute(&mut **tx)
    .await?;
    get_batch(tx, m, batch).await
}

// ---------------------------------------------------------------------
// Archivo histórico
// ---------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct HistoricalInvoice {
    pub id: Uuid,
    pub direction: String,
    pub move_type: String,
    pub name: String,
    pub state: String,
    pub cfdi_uuid: Option<Uuid>,
    pub partner_name: String,
    pub sales_order_folio: Option<String>,
    pub project_id: Option<Uuid>,
    pub project_name: Option<String>,
    pub invoice_date: NaiveDate,
    pub currency_id: String,
    pub amount_untaxed: Decimal,
    pub amount_total: Decimal,
    pub amount_residual: Decimal,
    pub payment_state: String,
}

pub async fn historical_invoices(
    tx: &mut Tx,
    m: &Membership,
    project: Option<Uuid>,
) -> Result<Vec<HistoricalInvoice>, OdooError> {
    require_history(m)?;
    Ok(sqlx::query_as(
        "SELECT h.id, h.direction, h.move_type, h.name, h.state, h.cfdi_uuid, p.legal_name AS partner_name, \
                s.folio AS sales_order_folio, h.project_id, pr.name AS project_name, h.invoice_date, \
                h.currency_id::text, h.amount_untaxed, h.amount_total, h.amount_residual, h.payment_state \
         FROM mh.historical_invoices h \
         JOIN mh.parties p ON p.company_id = h.company_id AND p.id = h.partner_id \
         LEFT JOIN mh.sales_orders s ON s.company_id = h.company_id AND s.id = h.sales_order_id \
         LEFT JOIN mh.projects pr ON pr.company_id = h.company_id AND pr.id = h.project_id \
         WHERE ($1::uuid IS NULL OR h.project_id = $1) \
         ORDER BY h.invoice_date DESC, h.name LIMIT 1000",
    )
    .bind(project)
    .fetch_all(&mut **tx)
    .await?)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Relink {
    pub project_id: Option<Uuid>,
}

/// Corrige la obra de una factura histórica (auditado por trigger).
pub async fn relink_invoice(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
    r: Relink,
) -> Result<(), OdooError> {
    require_admin(m)?;
    let n = sqlx::query("UPDATE mh.historical_invoices SET project_id = $2 WHERE id = $1")
        .bind(id)
        .bind(r.project_id)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(OdooError::NotFound);
    }
    Ok(())
}
